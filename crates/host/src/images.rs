//! Bounded private image storage. The Store mutex serializes upload, removal and
//! command admission. Receipt references pin bytes; staging is never auto-evicted.
use crate::Store;
use deck2_shared::{ImageAttachment, LeadImage, Mode, ProjectBinding, Receipt};
use image::GenericImageView;
use rusqlite::{OptionalExtension, params};
use std::{
    collections::HashMap,
    io::{Cursor, Read},
    os::unix::fs::MetadataExt,
    path::{Component, Path},
};
pub const MAX_IMAGE: usize = 5 * 1024 * 1024;

const LEAD_IMAGE_REVISION: u32 = 1;
const MAX_MESSAGE_IMAGES: usize = 8;
const MAX_MESSAGE_BYTES: u64 = 20 * 1024 * 1024;

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub(crate) struct ShareImage {
    pub(crate) path: String,
    pub(crate) caption: Option<String>,
    pub(crate) request_id: String,
}

impl ShareImage {
    pub(crate) fn parse(args: &serde_json::Value) -> Result<Self, String> {
        let request: Self = serde_json::from_value(args.clone())
            .map_err(|_| "Expected a project-relative path, requestId and optional caption")?;
        if !valid_request_id(&request.request_id) {
            return Err("requestId must be between 1 and 128 bytes".into());
        }
        if request
            .caption
            .as_deref()
            .is_some_and(|caption| !valid_caption(caption))
        {
            return Err("Caption must be at most 4096 bytes".into());
        }
        let path = request.source_path();
        if path.as_os_str().is_empty()
            || request.path.len() > 4096
            || !path
                .components()
                .all(|part| matches!(part, Component::Normal(_)))
        {
            return Err("Expected a project-relative image path without parent components".into());
        }
        Ok(request)
    }

    pub(crate) fn source_path(&self) -> &Path {
        let path = Path::new(&self.path);
        path.strip_prefix(".").unwrap_or(path)
    }

    pub(crate) fn fingerprint(&self) -> String {
        // Retry identity depends only on the arguments so it survives source removal.
        crate::tasks::digest(
            serde_json::json!([self.path, self.caption])
                .to_string()
                .as_bytes(),
        )
    }
}

fn valid_request_id(id: &str) -> bool {
    !id.trim().is_empty() && id.len() <= 128 && !id.chars().any(char::is_control)
}

fn valid_caption(caption: &str) -> bool {
    caption.len() <= 4096 && !caption.contains('\0')
}

/// Open the admitted project by descriptor and verify the exact directory identity.
pub(crate) fn read_project_image(project: &ProjectBinding, path: &Path) -> Result<Vec<u8>, String> {
    let root = crate::git_review::directory(Path::new(&project.root))?;
    if !crate::project_identity::matches_file(project.identity.as_deref(), &root) {
        return Err("Assigned project directory was replaced".into());
    }
    let file = crate::git_review::open(&root, path, false)
        .map_err(|_| "Image file unavailable within the selected project")?;
    if !file
        .metadata()
        .map_err(|_| "Cannot inspect image file")?
        .is_file()
    {
        return Err("Only regular image files are supported".into());
    }
    let mut bytes = Vec::new();
    file.take(MAX_IMAGE as u64 + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| "Cannot read project image")?;
    Ok(bytes)
}

/// Share one decoder and allocation ceiling across browser uploads and the Lead bridge.
pub(crate) async fn decode_image<B: AsRef<[u8]> + Send + 'static>(
    read: impl FnOnce() -> Result<B, String> + Send + 'static,
) -> Result<(ImageAttachment, B), String> {
    static DECODER: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(1);
    let permit = DECODER
        .acquire()
        .await
        .map_err(|_| "Image decoder unavailable")?;
    tokio::task::spawn_blocking(move || {
        let _permit = permit;
        let bytes = read()?;
        let metadata = validate(bytes.as_ref())?;
        Ok((metadata, bytes))
    })
    .await
    .map_err(|_| "Image decoder unavailable")?
}

fn existing_lead_image(
    conn: &rusqlite::Connection,
    receipt: &str,
    request_id: &str,
    fingerprint: &str,
) -> Result<Option<String>, String> {
    let existing: Option<(String, String)> = conn
        .query_row(
            "SELECT image_id,fingerprint FROM lead_image_shares WHERE receipt=?1 AND request_id=?2",
            params![receipt, request_id],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .optional()
        .map_err(|_| "Cannot inspect previous Lead image share")?;
    match existing {
        Some((id, previous)) if previous == fingerprint => Ok(Some(id)),
        Some(_) => Err("requestId conflicts with a previous Lead image share".into()),
        None => Ok(None),
    }
}

impl Store {
    pub(crate) fn init_lead_image_shares(&self) -> Result<(), String> {
        if Self::schema_revision(&self.conn)? >= LEAD_IMAGE_REVISION {
            return Ok(());
        }
        // Retention also applies when a schema-18 rollback binary deletes images
        // or sessions using the legacy tables.
        self.conn
            .execute_batch(
                "CREATE TABLE lead_image_shares (
                image_id TEXT PRIMARY KEY NOT NULL,
                session TEXT NOT NULL,
                receipt TEXT NOT NULL,
                attempt TEXT NOT NULL,
                request_id TEXT NOT NULL,
                fingerprint TEXT NOT NULL,
                caption TEXT,
                created_ms INTEGER NOT NULL,
                UNIQUE(receipt,request_id)
            );
            CREATE INDEX lead_image_shares_session ON lead_image_shares(session);
            CREATE TRIGGER lead_image_shares_delete_receipt AFTER DELETE ON receipts
            BEGIN
                DELETE FROM lead_image_shares WHERE receipt=OLD.id;
            END;
            CREATE TRIGGER lead_image_shares_retain_image BEFORE DELETE ON images
            WHEN EXISTS (SELECT 1 FROM lead_image_shares WHERE image_id=OLD.id)
            BEGIN
                SELECT RAISE(ABORT,'Admitted image references are retained');
            END;",
            )
            .map_err(|_| "Cannot initialize Lead image storage")?;
        self.conn
            .execute(
                "INSERT INTO meta VALUES('schema_revision',?1)
             ON CONFLICT(key) DO UPDATE SET value=excluded.value",
                [LEAD_IMAGE_REVISION.to_string()],
            )
            .map_err(|_| "Cannot publish Lead image schema revision")?;
        Ok(())
    }

    pub(crate) fn existing_lead_image(
        &self,
        receipt: &str,
        request_id: &str,
        fingerprint: &str,
    ) -> Result<Option<String>, String> {
        existing_lead_image(&self.conn, receipt, request_id, fingerprint)
    }

    pub(crate) fn publish_lead_image(
        &self,
        receipt: &Receipt,
        request: &ShareImage,
        fingerprint: &str,
        image: Result<(ImageAttachment, Vec<u8>), String>,
    ) -> Result<String, String> {
        let tx = rusqlite::Transaction::new_unchecked(
            &self.conn,
            rusqlite::TransactionBehavior::Immediate,
        )
        .map_err(|_| "Cannot begin Lead image share")?;
        if let Some(id) = existing_lead_image(&tx, &receipt.id, &request.request_id, fingerprint)? {
            return Ok(id);
        }
        // Another copy of this request can succeed while the source disappears.
        // Resolve retries above before propagating any file or decoder error.
        let (metadata, bytes) = image?;
        let (count, size): (usize, u64) = tx
            .query_row(
                "SELECT COUNT(*), COALESCE(SUM(length(images.bytes)),0)
             FROM lead_image_shares JOIN images ON images.id=lead_image_shares.image_id
             WHERE receipt=?1",
                [&receipt.id],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .map_err(|_| "Cannot inspect Lead message images")?;
        if count >= MAX_MESSAGE_IMAGES {
            return Err("Use up to 8 images per message".into());
        }
        if size + metadata.size > MAX_MESSAGE_BYTES {
            return Err("Images exceed 20 MiB per message".into());
        }
        tx.execute(
            "INSERT INTO images VALUES (?1,?2,?3,?4,?5)",
            params![
                metadata.id,
                receipt.session,
                format!("lead:{}", metadata.id),
                serde_json::to_string(&metadata).map_err(|_| "Cannot encode Lead image")?,
                bytes
            ],
        )
        .map_err(|_| "Cannot persist Lead image")?;
        tx.execute(
            "INSERT INTO lead_image_shares
             (image_id,session,receipt,attempt,request_id,fingerprint,caption,created_ms)
             VALUES (?1,?2,?3,?4,?5,?6,?7,?8)",
            params![
                metadata.id,
                receipt.session,
                receipt.id,
                receipt.attempt,
                request.request_id,
                fingerprint,
                request.caption,
                crate::now()
            ],
        )
        .map_err(|_| "Cannot record Lead image share")?;
        tx.commit().map_err(|_| "Cannot commit Lead image share")?;
        Ok(metadata.id)
    }

    pub(crate) fn lead_image_projection(
        &self,
        receipt: Option<&str>,
    ) -> Result<HashMap<String, Vec<LeadImage>>, String> {
        let filter = if receipt.is_some() {
            "WHERE share.receipt=?1"
        } else {
            ""
        };
        let mut stmt = self
            .conn
            .prepare_cached(&format!(
                "SELECT share.receipt,share.caption,images.metadata FROM lead_image_shares share
             JOIN images ON images.id=share.image_id AND images.session=share.session
             {filter} ORDER BY share.rowid",
            ))
            .map_err(|_| "Cannot read Lead images")?;
        let mut rows = if let Some(id) = receipt {
            stmt.query([id])
        } else {
            stmt.query([])
        }
        .map_err(|_| "Cannot read Lead images")?;
        let mut result: HashMap<String, Vec<LeadImage>> = HashMap::new();
        while let Some(row) = rows.next().map_err(|_| "Cannot read Lead images")? {
            let id = row.get(0).map_err(|_| "Invalid Lead image owner")?;
            let caption = row.get(1).map_err(|_| "Invalid Lead image caption")?;
            let metadata: String = row.get(2).map_err(|_| "Invalid Lead image metadata")?;
            let image: ImageAttachment =
                serde_json::from_str(&metadata).map_err(|_| "Invalid Lead image metadata")?;
            result.entry(id).or_default().push(LeadImage {
                image_id: image.id,
                caption,
                mime: image.mime,
                width: image.width,
                height: image.height,
            });
        }
        Ok(result)
    }
}

pub fn validate(bytes: &[u8]) -> Result<ImageAttachment, String> {
    if bytes.is_empty() || bytes.len() > MAX_IMAGE {
        return Err("Image must be between 1 byte and 5 MiB".into());
    }
    let format = image::guess_format(bytes).map_err(|_| "Unsupported image contents")?;
    let mime = match format {
        image::ImageFormat::Png => "image/png",
        image::ImageFormat::Jpeg => "image/jpeg",
        image::ImageFormat::WebP => "image/webp",
        _ => return Err("Only PNG, JPEG and WebP images are supported".into()),
    };
    let (width, height) = decode_pixels(bytes, format)?.dimensions();
    Ok(ImageAttachment {
        id: uuid::Uuid::new_v4().to_string(),
        digest: crate::tasks::digest(bytes),
        mime: mime.into(),
        size: bytes.len() as u64,
        width,
        height,
    })
}

pub(crate) const PNG_TOO_LARGE: &str =
    "The converted TIFF exceeds 5 MiB as a PNG. Reduce the image size and try again.";

// Called inside decode_image's blocking task and semaphore, before validate hashes the stored bytes.
pub(crate) fn browser_image(bytes: axum::body::Bytes) -> Result<axum::body::Bytes, String> {
    if bytes.len() > MAX_IMAGE {
        return Err("Image exceeds 5 MiB".into());
    }
    if image::guess_format(&bytes).ok() != Some(image::ImageFormat::Tiff) {
        return Ok(bytes);
    }
    let pixels = decode_pixels(&bytes, image::ImageFormat::Tiff)?;
    let pixels = match pixels.color() {
        image::ColorType::Rgb32F => image::DynamicImage::ImageRgb8(pixels.into_rgb8()),
        image::ColorType::Rgba32F => image::DynamicImage::ImageRgba8(pixels.into_rgba8()),
        _ => pixels,
    };
    // Allow one overflow byte so even a truncated PNG trailer is detected.
    let mut png = vec![0; MAX_IMAGE + 1];
    let mut output = Cursor::new(png.as_mut_slice());
    let result = pixels.write_to(&mut output, image::ImageFormat::Png);
    let written = output.position() as usize;
    if written > MAX_IMAGE {
        return Err(PNG_TOO_LARGE.into());
    }
    result.map_err(|_| "Cannot encode TIFF as PNG")?;
    png.truncate(written);
    Ok(png.into())
}

fn decode_pixels(bytes: &[u8], format: image::ImageFormat) -> Result<image::DynamicImage, String> {
    let reader = || {
        let mut r = image::ImageReader::with_format(Cursor::new(bytes), format);
        let mut limits = image::Limits::default();
        limits.max_image_width = Some(16384);
        limits.max_image_height = Some(16384);
        limits.max_alloc = Some(192 * 1024 * 1024);
        r.limits(limits);
        r
    };
    let (width, height) = reader()
        .into_dimensions()
        .map_err(|_| "Invalid image dimensions")?;
    if width == 0
        || height == 0
        || width > 16384
        || height > 16384
        || u64::from(width) * u64::from(height) > 40_000_000
    {
        return Err("Image exceeds 16384 pixels per side or 40 megapixels".into());
    }
    // Decode sequentially with an allocation ceiling, not just a trusted header.
    reader()
        .decode()
        .map_err(|_| "Malformed or unsupported image data".into())
}

impl Store {
    pub(crate) fn init_images(&self) -> Result<(), String> {
        self.conn.execute_batch("CREATE TABLE IF NOT EXISTS images (id TEXT PRIMARY KEY, session TEXT NOT NULL, upload TEXT NOT NULL, metadata TEXT NOT NULL, bytes BLOB NOT NULL, UNIQUE(session,upload)); CREATE TABLE IF NOT EXISTS image_cancellations (session TEXT NOT NULL, upload TEXT NOT NULL, PRIMARY KEY(session,upload));").map_err(|_|"Cannot initialize private image storage".into())
    }
    pub fn image(&self, session: &str, id: &str) -> Result<(ImageAttachment, Vec<u8>), String> {
        self.session_by_id(session)?;
        let (meta, bytes): (String, Vec<u8>) = self
            .conn
            .query_row(
                "SELECT metadata,bytes FROM images WHERE session=?1 AND id=?2",
                params![session, id],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .map_err(|_| "Unknown image in this conversation")?;
        let a: ImageAttachment =
            serde_json::from_str(&meta).map_err(|_| "Invalid image metadata")?;
        if a.id != id || a.size != bytes.len() as u64 || a.digest != crate::tasks::digest(&bytes) {
            return Err("Stored image integrity failed".into());
        }
        Ok((a, bytes))
    }
    pub fn cancel_upload(&self, session: &str, upload: &str) -> Result<(), String> {
        self.session_by_id(session)?;
        if !(8..=80).contains(&upload.len())
            || !upload
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'-')
        {
            return Err("Invalid upload identity".into());
        }
        // A repeated cancellation acknowledges an already durable removal even
        // when the bounded cancellation ledger has reached capacity.
        let cancelled: bool = self
            .conn
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM image_cancellations WHERE session=?1 AND upload=?2)",
                params![session, upload],
                |r| r.get(0),
            )
            .map_err(|_| "Cannot inspect removed upload")?;
        if cancelled {
            return Ok(());
        }
        if let Ok(a) = self.uploaded_image(session, upload) {
            self.remove_image(session, &a.id)?;
        }
        self.conn
            .execute(
                "INSERT OR IGNORE INTO image_cancellations VALUES (?1,?2)",
                params![session, upload],
            )
            .map_err(|_| "Cannot record removed upload")?;
        Ok(())
    }
    pub fn uploaded_image(&self, session: &str, upload: &str) -> Result<ImageAttachment, String> {
        let id: String = self
            .conn
            .query_row(
                "SELECT id FROM images WHERE session=?1 AND upload=?2",
                params![session, upload],
                |r| r.get(0),
            )
            .map_err(|_| "Upload has not been acknowledged")?;
        self.image(session, &id).map(|v| v.0)
    }
    pub fn command_images(
        &self,
        session: &str,
        ids: &[String],
    ) -> Result<Vec<ImageAttachment>, String> {
        if ids.len() > MAX_MESSAGE_IMAGES
            || ids.iter().collect::<std::collections::HashSet<_>>().len() != ids.len()
        {
            return Err("Use up to 8 distinct images per message".into());
        }
        let mut total = 0;
        let mut images = Vec::new();
        for id in ids {
            let shared: bool = self
                .conn
                .query_row(
                    "SELECT EXISTS(SELECT 1 FROM lead_image_shares WHERE image_id=?1)",
                    [id],
                    |row| row.get(0),
                )
                .map_err(|_| "Cannot inspect image admission")?;
            if shared {
                return Err("Lead screenshots are retained as reply images".into());
            }
            let (a, _) = self.image(session, id)?;
            total += a.size;
            if total > MAX_MESSAGE_BYTES {
                return Err("Images exceed 20 MiB per message".into());
            }
            images.push(a);
        }
        Ok(images)
    }
    pub fn upload_image(
        &self,
        session: &str,
        upload: &str,
        metadata: ImageAttachment,
        bytes: &[u8],
    ) -> Result<ImageAttachment, String> {
        self.session_by_id(session)?;
        if !(8..=80).contains(&upload.len())
            || !upload
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'-')
        {
            return Err("Invalid upload retry identity".into());
        }
        let cancelled: bool = self
            .conn
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM image_cancellations WHERE session=?1 AND upload=?2)",
                params![session, upload],
                |r| r.get(0),
            )
            .map_err(|_| "Cannot inspect removed upload")?;
        if cancelled {
            return Err("This upload was removed; select the image again".into());
        }
        let existing: Option<String> = self
            .conn
            .query_row(
                "SELECT id FROM images WHERE session=?1 AND upload=?2",
                params![session, upload],
                |r| r.get(0),
            )
            .optional()
            .map_err(|_| "Cannot inspect upload")?;
        if let Some(id) = existing {
            let (a, _) = self.image(session, &id)?;
            return if a.digest == metadata.digest {
                Ok(a)
            } else {
                Err("Upload identity conflicts with previous image".into())
            };
        }
        let mut pinned: std::collections::HashSet<_> = self
            .all()?
            .into_iter()
            .flat_map(|r| r.attachments.into_iter().map(|a| a.id))
            .collect();
        let mut imports = self
            .conn
            .prepare(
                "SELECT destination FROM migration_items
            WHERE kind='image' AND destination IS NOT NULL
            UNION ALL SELECT image_id FROM lead_image_shares",
            )
            .map_err(|_| "Cannot read pinned images")?;
        for row in imports
            .query_map([], |r| r.get::<_, String>(0))
            .map_err(|_| "Cannot read imported images")?
        {
            pinned.insert(row.map_err(|_| "Cannot read imported image")?);
        }
        let mut stmt = self
            .conn
            .prepare("SELECT id,length(bytes) FROM images")
            .map_err(|_| "Cannot inspect staged images")?;
        let rows = stmt
            .query_map([], |r| {
                Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)? as u64))
            })
            .map_err(|_| "Cannot inspect staging")?;
        let (mut count, mut size) = (0, bytes.len() as u64);
        for row in rows {
            let (id, n) = row.map_err(|_| "Cannot inspect staging")?;
            if !pinned.contains(&id) {
                count += 1;
                size += n;
            }
        }
        if count >= 128 || size > 128 * 1024 * 1024 {
            return Err(
                "Image staging is full; remove unused drafts before uploading more images".into(),
            );
        }
        self.conn
            .execute(
                "INSERT INTO images VALUES (?1,?2,?3,?4,?5)",
                params![
                    metadata.id,
                    session,
                    upload,
                    serde_json::to_string(&metadata).map_err(|_| "Cannot encode image")?,
                    bytes
                ],
            )
            .map_err(|_| "Cannot persist image")?;
        Ok(metadata)
    }
    pub fn remove_image(&self, session: &str, id: &str) -> Result<(), String> {
        self.image(session, id)?;
        let pinned: bool = self
            .conn
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM migration_items WHERE kind='image' AND destination=?1
                UNION ALL SELECT 1 FROM lead_image_shares WHERE image_id=?1)",
                [id],
                |r| r.get(0),
            )
            .map_err(|_| "Cannot read imported image")?;
        if pinned
            || self
                .all()?
                .iter()
                .any(|r| r.attachments.iter().any(|a| a.id == id))
        {
            return Err("Admitted image references are retained".into());
        }
        self.conn
            .execute(
                "DELETE FROM images WHERE session=?1 AND id=?2",
                params![session, id],
            )
            .map_err(|_| "Cannot remove staged image")?;
        Ok(())
    }
    /// Paths exist only during the owning native attempt; the directory is private.
    pub fn native_images(
        &self,
        r: &deck2_shared::Receipt,
    ) -> Result<(tempfile::TempDir, Vec<serde_json::Value>), String> {
        let dir = tempfile::Builder::new()
            .prefix("deck2-images-")
            .tempdir()
            .map_err(|_| "Cannot prepare private images")?;
        let mut parts = Vec::new();
        for (i, expected) in r.attachments.iter().enumerate() {
            let (a, bytes) = self.image(&r.session, &expected.id)?;
            if &a != expected {
                return Err("Admitted image integrity changed".into());
            }
            let ext = match a.mime.as_str() {
                "image/png" => "png",
                "image/jpeg" => "jpg",
                "image/webp" => "webp",
                _ => return Err("Invalid stored image format".into()),
            };
            let path = dir.path().join(format!("{i}.{ext}"));
            use std::io::Write;
            use std::os::unix::fs::OpenOptionsExt;
            let mut file = std::fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .mode(0o600)
                .open(&path)
                .map_err(|_| "Cannot prepare private image")?;
            file.write_all(&bytes)
                .map_err(|_| "Cannot prepare private image")?;
            parts.push(serde_json::json!({"type":"localImage","path":path}));
        }
        Ok((dir, parts))
    }
}

pub(crate) fn inspect(conn: &rusqlite::Connection) -> Result<(), String> {
    let invalid = "Invalid private image state; preserve it for inspection";
    let mut stmt = conn
        .prepare("SELECT id,session,upload,metadata,length(bytes) FROM images")
        .map_err(|_| invalid)?;
    let rows = stmt
        .query_map([], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
                r.get::<_, String>(3)?,
                r.get::<_, i64>(4)?,
            ))
        })
        .map_err(|_| invalid)?;
    conn.prepare("SELECT session,upload FROM image_cancellations")
        .map_err(|_| invalid)?;
    let mut identities = HashMap::new();
    let mut lead_uploads = std::collections::HashSet::new();
    for row in rows {
        let (id, session, upload, metadata, len) = row.map_err(|_| invalid)?;
        let a: ImageAttachment = serde_json::from_str(&metadata).map_err(|_| invalid)?;
        if a.id != id
            || uuid::Uuid::parse_str(&id).is_err()
            || upload.len() > 80
            || a.digest.len() != 64
            || !a.digest.bytes().all(|b| b.is_ascii_hexdigit())
            || !matches!(a.mime.as_str(), "image/png" | "image/jpeg" | "image/webp")
            || len <= 0
            || len as usize > MAX_IMAGE
            || a.size != len as u64
            || a.width == 0
            || a.height == 0
            || a.width > 16384
            || a.height > 16384
            || u64::from(a.width) * u64::from(a.height) > 40_000_000
        {
            return Err(invalid.into());
        }
        conn.query_row("SELECT id FROM sessions WHERE id=?1", [&session], |r| {
            r.get::<_, String>(0)
        })
        .map_err(|_| invalid)?;
        if let Some(shared_id) = upload.strip_prefix("lead:") {
            if shared_id != id {
                return Err(invalid.into());
            }
            lead_uploads.insert(id.clone());
        }
        identities.insert(id, (session, a));
    }
    let mut stmt = conn
        .prepare("SELECT body FROM receipts")
        .map_err(|_| invalid)?;
    let mut lead_receipts = HashMap::new();
    for body in stmt
        .query_map([], |r| r.get::<_, String>(0))
        .map_err(|_| invalid)?
    {
        let r: deck2_shared::Receipt =
            serde_json::from_str(&body.map_err(|_| invalid)?).map_err(|_| invalid)?;
        if r.attachments.len() > MAX_MESSAGE_IMAGES
            || r.attachments.iter().map(|a| a.size).sum::<u64>() > MAX_MESSAGE_BYTES
            || r.attachments
                .iter()
                .map(|a| &a.id)
                .collect::<std::collections::HashSet<_>>()
                .len()
                != r.attachments.len()
        {
            return Err(invalid.into());
        }
        for a in &r.attachments {
            if lead_uploads.contains(&a.id)
                || identities.get(&a.id) != Some(&(r.session.clone(), a.clone()))
            {
                return Err(invalid.into());
            }
        }
        if !lead_uploads.is_empty() && r.mode == Mode::SessionV1 {
            lead_receipts.insert(r.id, (r.session, r.attempt, 0, 0));
        }
    }
    if Store::schema_revision(conn)? >= LEAD_IMAGE_REVISION {
        let mut stmt = conn
            .prepare(
                "SELECT image_id,session,receipt,attempt,request_id,fingerprint,caption,created_ms
             FROM lead_image_shares",
            )
            .map_err(|_| invalid)?;
        let mut rows = stmt.query([]).map_err(|_| invalid)?;
        while let Some(row) = rows.next().map_err(|_| invalid)? {
            let id: String = row.get(0).map_err(|_| invalid)?;
            let session: String = row.get(1).map_err(|_| invalid)?;
            let receipt: String = row.get(2).map_err(|_| invalid)?;
            let attempt: String = row.get(3).map_err(|_| invalid)?;
            let request_id: String = row.get(4).map_err(|_| invalid)?;
            let fingerprint: String = row.get(5).map_err(|_| invalid)?;
            let caption: Option<String> = row.get(6).map_err(|_| invalid)?;
            let created_ms: u64 = row.get(7).map_err(|_| invalid)?;
            let (image_session, metadata) = identities.get(&id).ok_or(invalid)?;
            let (owner, attempt_id, count, bytes) =
                lead_receipts.get_mut(&receipt).ok_or(invalid)?;
            *count += 1;
            *bytes += metadata.size;
            if !lead_uploads.remove(&id)
                || &session != image_session
                || &session != owner
                || &attempt != attempt_id
                || !valid_request_id(&request_id)
                || fingerprint.len() != 64
                || !fingerprint.bytes().all(|b| b.is_ascii_hexdigit())
                || caption
                    .as_deref()
                    .is_some_and(|caption| !valid_caption(caption))
                || created_ms == 0
                || *count > MAX_MESSAGE_IMAGES
                || *bytes > MAX_MESSAGE_BYTES
            {
                return Err(invalid.into());
            }
        }
    }
    if !lead_uploads.is_empty() {
        return Err(invalid.into());
    }
    Ok(())
}

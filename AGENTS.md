# Compilaciones de Deck2

- Conserva una sola compilación en el proyecto. El ejecutable que se entrega es `dist/deck2`. Al publicar una actualización, reemplázalo de forma atómica después de verificar el nuevo binario.
- Usa un único directorio de Cargo para compilar y probar. Si otro proceso lo está usando, espera a que termine.
- Conserva `target/debug/` entre tareas (dependencias, caché incremental y binarios de pruebas). Borrar la caché incremental o los binarios de `deck2` obliga a recompilar `deck2` desde cero (~4–5 min).
- Al terminar una tarea, si `target/debug/` supera 8 GB, elimina primero los artefactos que la última compilación no tocó: las entradas de `deps/`, `build/`, `.fingerprint/` e `incremental/` más antiguas que el inicio de esa compilación. Si sigue por encima de 8 GB, o si cambió la toolchain de Rust, elimina `target/debug/` completo.
- Conserva también las dependencias de `target/release/` entre publicaciones: compilarlas desde cero cuesta ~15–20 min, y conservadas el build de release solo recompila `deck2` (~3–5 min). Después de publicar o descartar el binario, elimina únicamente los ejecutables de `deck2` en release (`target/release/deck2` y `target/release/deps/deck2-*`). Si `target/release/` supera 4 GB, aplica la misma limpieza de artefactos antiguos que en `target/debug/`; si sigue por encima, o si cambió la toolchain de Rust, elimínalo completo.

# CI y publicación de versiones

- GitHub Actions ejecuta CI y publica automáticamente solo para Linux x86-64. Publica Linux aunque no haya un Mac disponible. Quita `verify-macos` de las comprobaciones obligatorias y mantén editables las versiones de GitHub.
- En un Mac con Apple Silicon, ejecuta `python3 scripts/release-macos.py --verify-only` para verificar, `--dry-run` para ensayar y `--publish` para adjuntar los archivos a una versión existente. Puedes saltar versiones intermedias y elegir directamente la más reciente o indicar `--tag v2.x.y`.
- Al publicar macOS, conserva los archivos de Linux y su fila en `checksums.txt`. Nunca cambies `--latest`. Mantén la clave privada Ed25519 fuera del repositorio y los registros, con permisos 0600. Usa `--key` para indicar su ruta.
- Si la última versión solo incluye Linux, los clientes antiguos de macOS pueden mostrar un error de metadatos. Usa el instalador actualizado con Python 3 o indica una versión compatible con `--version`.
- Si trabajas en Linux, informa de que la verificación nativa en Apple Silicon queda pendiente. Consulta `docs/releasing.md` para recuperar una publicación parcial.

# Pruebas

- La suite completa (`cargo test --locked -p deck2`) debe tardar como máximo 5 minutos incluida la compilación incremental. Ningún test debería superar ~60 s: el más lento fija el mínimo de toda la suite.
- `.cargo/config.toml` pone `TMPDIR=/dev/shm`: los tests crean muchas bases SQLite con `synchronous=FULL` y cada `fsync` en el disco de WSL2 cuesta ~0,5 s. No alargues las rutas temporales: algunos tests crean sockets Unix cerca del límite `SUN_LEN`. Los tests de CBM dejan directorios de solo lectura (~100 KB por corrida). Al terminar, si no hay compilaciones ni pruebas en curso, elimina de `/dev/shm` solo las entradas de tu usuario con nombres `.tmp*`, de 6 caracteres alfanuméricos, `deck2-*` o `rustc*`; antes de borrarlas, dales permiso de escritura (`chmod -R u+w`).
- El perfil `dev` compila las dependencias optimizadas. No cambies `[profile.dev]` ni variables que Cargo registra en la huella de compilación (por ejemplo `RUSTC_BOOTSTRAP`) sin necesidad: invalidan todas las dependencias y cuestan ~15 min de recompilación.
- Para iterar, ejecuta solo los tests del área tocada (por ejemplo `cargo test -p deck2 --lib native::`) y deja la suite completa para antes de publicar.
- Evita acumular copias de ejecutables anteriores en `target/`, `dist/` o el directorio de instalación. Si el daemon aún usa la versión anterior, conserva esa copia únicamente hasta verificar el reinicio con la nueva versión.
- Limita la limpieza a artefactos de compilación. Antes de borrar un directorio compartido, identifica y conserva sus bases de datos, respaldos de sesiones y evidencias de pruebas.

# Continuidad de las sesiones

- Deck no debe bloquear el trabajo del usuario. Actualizar la interfaz o recuperar la conexión debe permitir seguir redactando y conservar la cola. Limita las esperas por permisos o por un resultado incierto a las operaciones que realmente dependan de ellos.

- Deck debe permitir que las personas retomen su trabajo en la misma sesión. Un intento interrumpido puede tener un resultado desconocido incluso después de liberar el proceso que lo ejecutaba.
- Cuando se confirme que el intento dejó de ejecutarse, libera su reserva y atiende el siguiente mensaje de la cola una sola vez. Conserva el contexto nativo, el historial, las respuestas parciales y las decisiones registradas. Nunca reenvíes automáticamente el turno interrumpido.
- Si un proceso o una aprobación aún requiere atención, muestra qué está esperando la sesión y cómo continuar. Verifica la continuidad con un mensaje en cola, tanto con el daemon en marcha como después de un reinicio.

# Pull Requests

- Ningún PR debe superar las 20.000 líneas de diff: la API de GitHub rechaza diffs mayores para las herramientas de revisión. Si un cambio va a superar ese límite, divídelo en PRs más pequeños y secuenciales.

## CodeOtter review and team learnings

- Validate every finding against the reviewed commit and the current PR head before recommending a fix, dismissal or merge. Trace the affected code and check the claim with a focused test, reproduction or source evidence. Separate a real defect from a test coverage gap, a false positive or an issue already fixed. Keep inconclusive findings open.
- For a confirmed false positive, record the commit, the disputed claim, the evidence and when the warning would be valid. Check for an existing learning before proposing a new one. Keep each rule specific enough to catch genuine regressions.
- With user authorization to post, reply directly to CodeOtter’s inline review comment. Explain the evidence, then send one separate reply per rule starting with `@codeotter remember <rule>`. Replace `<rule>` with the condition to check and when to flag it. Omit secrets and private data.
- If the finding appears only in a PR summary, use a relevant existing CodeOtter inline thread in this repository and reference the original PR and finding. If none exists, report the rule as pending. General PR comments and new threads started by the agent did not trigger learning in this repository.
- Verify that CodeOtter explicitly confirms the rule was saved as a team learning. Link to that confirmation in the handoff. A dismissal or a posted command alone leaves the learning unconfirmed. Check the thread before retrying to avoid duplicates.

<!-- REPOWISE_AGENTS:START — Do not edit below this line. Auto-generated by Repowise. -->
## Codebase Intelligence for deck-next (Repowise)

Last indexed: 2026-12-07 (commit bd9bb91).

For any question about this codebase, call a Repowise tool first (get_answer for how/where/why questions, search_codebase for an identifier, get_context for callers or a file).
- Before a rename: `get_context(targets=["<symbol>"], include=["references"])`.
- Before changing how a file works: `get_why(targets=["<file>"])`.
- Noisy commands (tests, builds): `repowise distill <cmd>`.
- Settings: `repowise config list`, then `config explain <key>`.
- Record a decision you reasoned out: `repowise decision add --help`.

<!-- REPOWISE_AGENTS:END -->

# Corrección de metadatos

**Cuándo usar este contenido** — Comprobar títulos, descripciones y enlaces canónicos en HTML.

[Índice de instrucciones](../README.md) · [Fuente](../../../crates/host/assets/session-skills.json) · [Licencia del paquete](../../../crates/host/assets/session-skills.LICENSE)

**Entrega bajo demanda.** La habilidad se carga por su identificador.

- Clave en el catálogo — `skills[name="fixing-metadata"].resources["SKILL.md"].text`
- SHA-256 — `c2f7633be716978c4bcd77fa7f4c1ed10a16934286e73e9308823232d3f14769`

## Traducción al español

> Traducción asistida por modelos locales. Para comprobar una condición o copiar un literal, consulte el original al final de la página.

**Descripción** — Auditar y corregir metadatos HTML, incluyendo títulos de página, meta descripciones, URL canónicas, etiquetas Open Graph, tarjetas de Twitter, favicons, datos estructurados JSON -LD y directivas de robots. Utilice al agregar metadatos SEO, fijar previsiones de acciones sociales, revisar etiquetas Open Graph, configurar URLs canónicas, o enviar nuevas páginas que necesitan meta etiquetas correctas.


- `name` — `fixing-metadata`
- `version` — `1.0.1`
- `license` — `MIT`



### Flujo de trabajo

1. Identificar páginas con metadatos faltantes o incorrectos (títulos, descripciones, canónicas, etiquetas OG)
2. Auditoría con arreglo a las normas de prioridad que figuran a continuación — Solucionar problemas críticos (duplicados, indexación) primero
3. Asegúrese de que el título, la descripción, canónico y og:url estén de acuerdo entre sí.
4. Verificar que las tarjetas sociales se muestren correctamente en una URL real, no en un localhost
5. Mantenga las diferencias mínimas y con alcance solo a los metadatos — No refactorizar código no relacionado
### Cuándo aplicar

Consulte estas pautas cuando:
- Agregar o cambiar títulos de páginas, descripciones, canónicos, robots
- Implementar metadatos de Open Graph o de tarjetas de Twitter
- configuración de favicons, iconos de aplicaciones, manifiesto, color de tema
- creación de componentes SEO compartidos o metadatos de diseño predeterminados
- Adición de datos estructurados (JSON -LD)
- cambiar la configuración regional, los idiomas alternativos o el enrutamiento canónico
- Enviar nuevas páginas, páginas de marketing o enlaces compartibles

### categorías de reglas por prioridad

| prioridad | categoría | impacto |
|----------|----------|--------|
| 1 | Corrección y duplicación | crítico |
| 2 | Título y descripción | alto |
| 3 | Canónico e indexación | alto |
| 4 | tarjetas sociales | alto |
| 5 | iconos y manifiesto | medio |
| 6 | datos estructurados | medio |
| 7 | locale y alternativas | bajo-medio |
| 8 | límites de herramienta | crítico |

### referencia rápida

#### 1. Corrección y duplicación (crítica)

- definir metadatos en un solo lugar por página, evitar sistemas de la competencia
- no emita etiquetas duplicadas de título, descripción, canónicas o robots
- Los metadatos deben ser deterministas, no deben tener valores aleatorios o inestables.
- escapar y desinfectar cualquier cadena generada por el usuario o dinámica
- Cada página debe tener valores predeterminados seguros para el título y la descripción

#### 2. título y descripción (alta)

- Cada página debe tener un título
- Usar un formato de título consistente en todo el sitio
- mantener los títulos cortos y legibles, evitar el relleno
- Las páginas que se pueden compartir o buscar deben tener una meta descripción
- Las descripciones deben ser de texto plano, sin marcado o cita spam

#### 3. canónico e indexación (alta)

- canónico debe apuntar a la URL preferida para la página
- Utilice noindex solo para páginas privadas, duplicadas o no públicas
- Los robots meta deben coincidir con la intención de acceso real
- Las vistas previas o las páginas de ensayo deben ser noindex de forma predeterminada cuando sea posible.
- Compruebe que las redirecciones, el mapa del sitio y las URL canónicas sean coherentes. Quite los parámetros de seguimiento y conserve una URL distinta para cada página de la paginación.

#### 4. tarjetas sociales (alta)

- Las páginas compartibles deben establecer título, descripción e imagen de Open Graph.
- Las imágenes de Open Graph y Twitter deben usar URL absolutas
- Prefieren dimensiones de imagen correctas y relaciones de aspecto estables
- og:url debe coincidir con la URL canónica
- utilizar un og:type sensible, por lo general sitio web o artículo
- establecer twitter:card apropiadamente, summary_large_image por defecto

#### 5. iconos y manifiesto (medio)

- incluir al menos un favicon que funcione en todos los navegadores
- incluir apple-touch-icon cuando sea relevante
- El manifiesto debe ser válido y referenciado cuando se usa
- Establecer el color del tema intencionalmente para evitar el cromo UI no coincidente
- Las rutas de iconos deben ser estables y almacenables en caché

#### 6. datos estructurados (medio)

- no agregue JSON -LD a menos que se asigne claramente al contenido de la página real
- JSON -LD debe ser válido y reflejar lo que realmente se representa
- No invente calificaciones, reseñas, precios ni detalles de la organización
- Prefieren un bloque de datos estructurado por página a menos que sea necesario

#### 7. locale y alternantes (bajo-medio)

- Establecer correctamente el atributo lang html
- establecer og:locale cuando existe la localización
- Agregar hreflang alterna solo cuando las páginas realmente existen
- Las páginas localizadas deben canonicalizar correctamente por localidad

#### 8. límites de herramientas (críticos)

- Prefiere cambios mínimos, no refactorice código no relacionado
- No migre frameworks o bibliotecas SEO a menos que se solicite
- seguir el patrón de metadatos existentes del proyecto (metadatos Next.js API , reacción-helmet, cabeza manual, etc.)

### orientación de revisión

- Solucionar problemas críticos primero (duplicados, canónicos, indexación)
- asegurar título, descripción, canónico, y og:url de acuerdo
- verificar las tarjetas sociales en una URL real, no localhost
- Prefieren metadatos estables y aburridos sobre los inteligentes o dinámicos.
- mantener las diferencias mínimas y con alcance solo a los metadatos

## Original para cotejo

<details>
<summary>Comparar con el texto original íntegro</summary>

```text
---
name: fixing-metadata
description: >
  Audit and fix HTML metadata including page titles, meta descriptions, canonical URLs, Open Graph
  tags, Twitter cards, favicons, JSON-LD structured data, and robots directives. Use when adding
  SEO metadata, fixing social share previews, reviewing Open Graph tags, setting up canonical URLs,
  or shipping new pages that need correct meta tags.
version: 1.0.1
license: MIT
---

## Workflow

1. Identify pages with missing or incorrect metadata (titles, descriptions, canonical, OG tags)
2. Audit against the priority rules below — fix critical issues (duplicates, indexing) first
3. Ensure title, description, canonical, and og:url all agree with each other
4. Verify social cards render correctly on a real URL, not localhost
5. Keep diffs minimal and scoped to metadata only — do not refactor unrelated code
## when to apply

Reference these guidelines when:
- adding or changing page titles, descriptions, canonical, robots
- implementing Open Graph or Twitter card metadata
- setting favicons, app icons, manifest, theme-color
- building shared SEO components or layout metadata defaults
- adding structured data (JSON-LD)
- changing locale, alternate languages, or canonical routing
- shipping new pages, marketing pages, or shareable links

## rule categories by priority

| priority | category | impact |
|----------|----------|--------|
| 1 | correctness and duplication | critical |
| 2 | title and description | high |
| 3 | canonical and indexing | high |
| 4 | social cards | high |
| 5 | icons and manifest | medium |
| 6 | structured data | medium |
| 7 | locale and alternates | low-medium |
| 8 | tool boundaries | critical |

## quick reference

### 1. correctness and duplication (critical)

- define metadata in one place per page, avoid competing systems
- do not emit duplicate title, description, canonical, or robots tags
- metadata must be deterministic, no random or unstable values
- escape and sanitize any user-generated or dynamic strings
- every page must have safe defaults for title and description

### 2. title and description (high)

- every page must have a title
- use a consistent title format across the site
- keep titles short and readable, avoid stuffing
- shareable or searchable pages should have a meta description
- descriptions must be plain text, no markdown or quote spam

### 3. canonical and indexing (high)

- canonical must point to the preferred URL for the page
- use noindex only for private, duplicate, or non-public pages
- robots meta must match actual access intent
- previews or staging pages should be noindex by default when possible
- compare redirects, sitemap and canonical for consistency. Drop tracking parameters while preserving distinct paginated URLs

### 4. social cards (high)

- shareable pages must set Open Graph title, description, and image
- Open Graph and Twitter images must use absolute URLs
- prefer correct image dimensions and stable aspect ratios
- og:url must match the canonical URL
- use a sensible og:type, usually website or article
- set twitter:card appropriately, summary_large_image by default

### 5. icons and manifest (medium)

- include at least one favicon that works across browsers
- include apple-touch-icon when relevant
- manifest must be valid and referenced when used
- set theme-color intentionally to avoid mismatched UI chrome
- icon paths should be stable and cacheable

### 6. structured data (medium)

- do not add JSON-LD unless it clearly maps to real page content
- JSON-LD must be valid and reflect what is actually rendered
- do not invent ratings, reviews, prices, or organization details
- prefer one structured data block per page unless required

### 7. locale and alternates (low-medium)

- set the html lang attribute correctly
- set og:locale when localization exists
- add hreflang alternates only when pages truly exist
- localized pages must canonicalize correctly per locale

### 8. tool boundaries (critical)

- prefer minimal changes, do not refactor unrelated code
- do not migrate frameworks or SEO libraries unless requested
- follow the project's existing metadata pattern (Next.js metadata API, react-helmet, manual head, etc.)

## review guidance

- fix critical issues first (duplicates, canonical, indexing)
- ensure title, description, canonical, and og:url agree
- verify social cards on a real URL, not localhost
- prefer stable, boring metadata over clever or dynamic
- keep diffs minimal and scoped to metadata only
```

</details>

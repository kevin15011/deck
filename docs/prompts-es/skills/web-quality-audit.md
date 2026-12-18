# Auditoría de calidad web

**Cuándo usar este contenido** — Evaluar rendimiento, accesibilidad, posicionamiento y buenas prácticas de un sitio.

[Índice de instrucciones](../README.md) · [Fuente](../../../crates/host/assets/session-skills.json) · [Licencia del paquete](../../../crates/host/assets/session-skills.LICENSE)

**Entrega bajo demanda.** La habilidad se carga por su identificador.

- Clave en el catálogo — `skills[name="web-quality-audit"].resources["SKILL.md"].text`
- SHA-256 — `b0fa86b835f4768859cf85c35ef4985d7fac59a0816d08cdee84d2c0ac478141`

## Traducción al español

> Traducción asistida por modelos locales. Para comprobar una condición o copiar un literal, consulte el original al final de la página.

**Descripción** — Auditar la calidad web, la accesibilidad, las Core Web Vitals, el SEO y las buenas prácticas del navegador con comprobaciones manuales y Lighthouse.

- `name` — `web-quality-audit`
- `license` — `MIT`
- `metadata` — `{"author": "web-quality-skills", "version": "1.0"}`



## Auditoría de calidad web

Revisión de calidad integral basada en auditorías de Google Lighthouse. Cubre el rendimiento, la accesibilidad, el SEO y las mejores prácticas en las comprobaciones 150 +.

> **Nota sobre Lighthouse v13 (desde octubre de 2025).** La categoría Performance pasó de las auditorías por oportunidad a las **Performance Insight Audits** ([announcement](https://developer.chrome.com/blog/moving-lighthouse-to-insights)). Varias auditorías que antes citaba esta habilidad se eliminaron o fusionaron, entre ellas *First Meaningful Paint*, *No Document Write*, *Uses Passive Event Listeners* y *Uses Rel Preload*. Las recomendaciones siguen vigentes. Solo cambió el formato del informe. Las auditorías de CLS (desplazamientos de diseño, animaciones sin composición e imágenes sin dimensiones) se agrupan en `cls-culprits-insight` y las de imágenes en `image-delivery-insight`. Los informes JSON de versiones anteriores de Lighthouse incluyen un conjunto más amplio de resultados, compatible con el actual.

### Cómo funciona

1. Analizar el code/project proporcionado para problemas de calidad
2. Categorizar los resultados por gravedad (crítico, alto, medio, bajo)
3. Proporcionar recomendaciones específicas y procesables
4. Incluir ejemplos de código para correcciones

### Categorías de auditoría

#### Rendimiento

**Core Web Vitals** — Evalúe el percentil 75 de los datos de campo por separado para móviles y equipos de escritorio. Informe de los datos de campo que falten por separado de los resultados de laboratorio.

* **LCP (Largest Contentful Paint) ≤ 2,5 s.** El elemento visible de mayor tamaño debe aparecer rápidamente. Optimice imágenes, fuentes y tiempo de respuesta del servidor.
* **INP (Interaction to Next Paint) ≤ 200 ms.** La respuesta a las interacciones debe percibirse como inmediata. Reduzca el tiempo de ejecución de JavaScript y divida las tareas largas.
* **CLS (Cumulative Layout Shift) ≤ 0,1.** Evite desplazamientos inesperados del contenido. Fije dimensiones explícitas para imágenes, contenido incrustado y anuncios.

**Optimización de recursos:**
* **Comprimir imágenes.** Utilice WebP/AVIF con los fallbacks. Sirve imágenes de tamaño correcto a través de `srcset` .
* **Minimizar JavaScript.** Eliminar el código no utilizado. Usa la división de código. Diferir los scripts no críticos.
* **Optimizar CSS.** Extraer CSS crítico. Eliminar estilos no utilizados. Evite `@import`.
* **Fuentes eficientes.** Use `font-display: swap`. Precargue las fuentes críticas e incluya solo los caracteres necesarios.

**Estrategia de carga:**
* **Preconecta con los orígenes.** Añade `<link rel="preconnect">` para dominios de terceros.
* **Precargue los recursos críticos.** Incluya las imágenes que determinan el LCP, las fuentes y el CSS del contenido visible sin desplazarse.
* **Difiera la carga del contenido que solo se ve al desplazarse.** Aplique esta técnica a imágenes, iframes y componentes pesados.
* **Caché eficaz.** TTL de caché larga para activos estáticos. Almacenamiento en caché inmutable para archivos hash.

#### Accesibilidad

**Percibible:**
* **Texto alternativo.** Cada `<img>` tiene un texto `alt` significativo. Imágenes decorativas utilizan `alt=""` .
* **Contraste de color.** El mínimo es de 4.5:1 para texto normal y 3:1 para texto grande (WCAG AA).
* **No confíes solo en el color.** Usa iconos, patrones o texto junto con los indicadores de color.
* **Subtítulos y transcripciones.** El video tiene subtítulos. El audio tiene transcripciones.

**Operable**

Recorra la tarea principal con Tab y Mayús+Tab. Active los controles con las teclas previstas, cierre los diálogos y compruebe que el foco vuelva a su lugar. Señale si el foco resulta invisible o queda atrapado, aunque se superen las comprobaciones automáticas.

* **Teclado accesible.** Todas las funciones disponibles a través del teclado. No hay trampas de teclado.
* **Enfoque visible.** Indicadores de enfoque claros en todos los elementos interactivos.
* **Enlaces de salto.** Ofrezca el enlace «Saltar al contenido principal» a quienes navegan con teclado.
* **Tiempo suficiente.** Los usuarios pueden ampliar los límites de tiempo. No hay contenido de avance automático sin controles.

**Comprensible:**
* **Lenguaje de página.** Establecer el atributo `lang` en `<html>`.
* **navegación coherente.** La misma estructura de navegación en todas las páginas.
* **Identificación de errores.** Errores de formulario claramente descritos y asociados con los campos.
* **Etiquetas e instrucciones.** Todas las entradas de formulario tienen etiquetas asociadas.

**Robusto:**
* **Valido HTML .** No hay IDs duplicados. Elementos correctamente anidados.
* **ARIA se usa correctamente.** Prefieren los elementos nativos. Los roles de ARIA coinciden con el comportamiento.
* **Nombre, rol, valor.** Los elementos interactivos tienen nombres accesibles y roles correctos.

#### SEO

**Rastreabilidad:**
* **Valido robots.txt .** No bloquea recursos importantes.
* **Mapa del sitio XML.** Lista todas las páginas importantes. Enviado a Search Console.
* **URL canónicas.** Evitar problemas de contenido duplicado.
* **Las páginas importantes deben estar libres de la directiva `noindex`.** Revise la etiqueta meta robots y las cabeceras HTTP.

**SEO en la página:**
* **Etiquetas de título únicas.** 50 -60 caracteres. Palabra clave principal incluida.
* **Meta descripciones.** 150 -160 caracteres. Es irresistible y único.
* **Jerarquía de encabezados.** Use un único `<h1>` y organice los demás encabezados de forma lógica.
* **Texto de enlace descriptivo.** No "haga clic aquí" o "lea más".

**SEO técnico:**
* **Compatibilidad con móviles.** Use un diseño adaptable y áreas táctiles de al menos 48px.
* **HTTPS.** Se requiere una conexión segura.
* **Carga rápida.** El rendimiento afecta directamente la clasificación.
* **Datos estructurados.** JSON -LD para fragmentos enriquecidos (Artículo, Producto, Preguntas frecuentes, etc.).

#### Buenas prácticas

**Seguridad:**
* **HTTPS en todas partes.** Sin contenido mixto. HSTS habilitado.
* **No hay bibliotecas vulnerables.** Mantén las dependencias actualizadas.
* **Cabeceras CSP.** Política de seguridad de contenido para evitar XSS.
* **No hay mapas de fuentes expuestas.** En la producción construye.

**Estándares modernos:**
* **No hay API obsoletas.** Reemplazar `document.write`, XHR síncrono, etc.
* **Tipo de documento válido.** Utilice `<!DOCTYPE html>`.
* **Charset declaró.** `<meta charset="UTF-8">` como primer elemento en `<head>`.
* **No hay errores de navegador.** Limpiar la consola. No hay problemas de CORS.

**UX patrones:**
* **No hay intersticios intrusivos.** Sobre todo en el móvil.
* **Borrar solicitudes de permiso.** Preguntar cuando sea necesario, con contexto.
* **Sin botones engañosos.** Los botones hacen lo que dicen.

### Niveles de gravedad

| Nivel | Descripción | Medidas |
|-------|-------------|--------|
| **Crítica** | Vulnerabilidades de seguridad, fallos completos | Arreglar inmediatamente |
| **Alto** | Fallas de Core Web Vitals, principales barreras 11y | Corrección antes del lanzamiento |
| **Mediano** | Oportunidades de rendimiento, mejoras SEO | Arreglar dentro de sprint |
| **Bajo** | Optimizaciones menores, calidad de código | Arreglar cuando sea conveniente |

### Formato de salida de auditoría

Al realizar una auditoría, estructura los hallazgos como:

```markdown
## Resultados de la auditoría

### Problemas críticos (X encontrado)
- **[Categoría]** Descripción del problema. Archivo: `path/to/file.js:123`
  - **Impacto:** Por qué esto importa
  - **Fix:** Cambio o recomendación de código específico

### Alta prioridad (X encontrado)
...

### Resumen
- Rendimiento: X problemas (Y crítico)
- Accesibilidad: X problemas (Y crítico)
- SEO: X problemas
- Mejores Prácticas: X cuestiones

### Prioridad recomendada
1. Primero arregle esto porque...
2. Entonces dirección...
3. Por fin optimizar...
```

### Lista de comprobación rápida

#### Comprobaciones de publicación cuando correspondan
- [ ] Core Web Vitals pasando
- [ ] No hay errores de accesibilidad ( axe/Lighthouse )
- [ ] Sin errores de consola
- [ ] HTTPS funcionando
- [ ] Meta tags presente

#### Revisión semanal
- [ ] Compruebe Search Console para problemas
- [ ] Revisión Core Web Vitals tendencias
- [ ] Actualizar dependencias
- [ ] Prueba con lector de pantalla

#### Buceo profundo mensual
- [ ] Auditoría completa con Lighthouse
- [ ] Perfil de rendimiento
- [ ] Auditoría de accesibilidad con usuarios reales
- [ ] SEO revisión de palabras clave

### Otras comprobaciones

Si ha medido un cuello de botella, consulte `performance-optimization` si está disponible. Para problemas con las URL canónicas o al compartir enlaces, considere `fixing-metadata`. El script opcional de análisis HTML solo está disponible en modo independiente y no puede verificar el comportamiento del teclado.

## Original para cotejo

<details>
<summary>Comparar con el texto original íntegro</summary>

````text
---
name: web-quality-audit
description: Audit web quality, accessibility, Core Web Vitals, SEO and browser best practices with manual and Lighthouse checks.
license: MIT
metadata:
  author: web-quality-skills
  version: "1.0"
---

# Web quality audit

Comprehensive quality review based on Google Lighthouse audits. Covers Performance, Accessibility, SEO, and Best Practices across 150+ checks.

> **Lighthouse v13 note (Oct 2025+).** Lighthouse has migrated the Performance category from per-opportunity audits to **Performance Insight Audits** ([announcement](https://developer.chrome.com/blog/moving-lighthouse-to-insights)). Several individual audit names this skill historically referenced — *First Meaningful Paint*, *No Document Write*, *Uses Passive Event Listeners*, *Uses Rel Preload* — have been removed or merged. The underlying *advice* is unchanged and still applies; only the report format moved. The CLS-related audits ("layout shifts", "non-composited animations", "unsized images") are now consolidated into a single `cls-culprits-insight`, and image audits are merged into `image-delivery-insight`. Treat older Lighthouse JSON output as a superset, not a contradiction.

## How it works

1. Analyze the provided code/project for quality issues
2. Categorize findings by severity (Critical, High, Medium, Low)
3. Provide specific, actionable recommendations
4. Include code examples for fixes

## Audit categories

### Performance

**Core Web Vitals** — Evaluate field data at the 75th percentile for mobile and desktop separately. Report missing field evidence separately from lab results.
* **LCP (Largest Contentful Paint) ≤ 2.5s.** The largest visible element must render quickly. Optimize images, fonts, and server response time.
* **INP (Interaction to Next Paint) ≤ 200ms.** User interactions must feel instant. Reduce JavaScript execution time and break up long tasks.
* **CLS (Cumulative Layout Shift) ≤ 0.1.** Content must not jump around. Set explicit dimensions on images, embeds, and ads.

**Resource Optimization:**
* **Compress images.** Use WebP/AVIF with fallbacks. Serve correctly sized images via `srcset`.
* **Minimize JavaScript.** Remove unused code. Use code splitting. Defer non-critical scripts.
* **Optimize CSS.** Extract critical CSS. Remove unused styles. Avoid `@import`.
* **Efficient fonts.** Use `font-display: swap`. Preload critical fonts. Subset to needed characters.

**Loading Strategy:**
* **Preconnect to origins.** Add `<link rel="preconnect">` for third-party domains.
* **Preload critical assets.** LCP images, fonts, and above-fold CSS.
* **Lazy load below-fold content.** Images, iframes, and heavy components.
* **Cache effectively.** Long cache TTLs for static assets. Immutable caching for hashed files.

### Accessibility

**Perceivable:**
* **Text alternatives.** Every `<img>` has meaningful `alt` text. Decorative images use `alt=""`.
* **Color contrast.** Minimum 4.5:1 for normal text, 3:1 for large text (WCAG AA).
* **Don't rely on color alone.** Use icons, patterns, or text alongside color indicators.
* **Captions and transcripts.** Video has captions. Audio has transcripts.

**Operable:**

Walk the main task using Tab and Shift+Tab. Activate controls with the expected
keys, close dialogs and check focus returns. Flag invisible focus or traps even
when automated checks pass.

* **Keyboard accessible.** All functionality available via keyboard. No keyboard traps.
* **Focus visible.** Clear focus indicators on all interactive elements.
* **Skip links.** Provide "Skip to main content" for keyboard users.
* **Sufficient time.** Users can extend time limits. No auto-advancing content without controls.

**Understandable:**
* **Page language.** Set `lang` attribute on `<html>`.
* **Consistent navigation.** Same navigation structure across pages.
* **Error identification.** Form errors clearly described and associated with fields.
* **Labels and instructions.** All form inputs have associated labels.

**Robust:**
* **Valid HTML.** No duplicate IDs. Properly nested elements.
* **ARIA used correctly.** Prefer native elements. ARIA roles match behavior.
* **Name, role, value.** Interactive elements have accessible names and correct roles.

### SEO

**Crawlability:**
* **Valid robots.txt.** Doesn't block important resources.
* **XML sitemap.** Lists all important pages. Submitted to Search Console.
* **Canonical URLs.** Prevent duplicate content issues.
* **No noindex on important pages.** Check meta robots and headers.

**On-Page SEO:**
* **Unique title tags.** 50-60 characters. Primary keyword included.
* **Meta descriptions.** 150-160 characters. Compelling and unique.
* **Heading hierarchy.** Single `<h1>`. Logical heading structure.
* **Descriptive link text.** Not "click here" or "read more".

**Technical SEO:**
* **Mobile-friendly.** Responsive design. Tap targets ≥ 48px.
* **HTTPS.** Secure connection required.
* **Fast loading.** Performance directly impacts ranking.
* **Structured data.** JSON-LD for rich snippets (Article, Product, FAQ, etc.).

### Best practices

**Security:**
* **HTTPS everywhere.** No mixed content. HSTS enabled.
* **No vulnerable libraries.** Keep dependencies updated.
* **CSP headers.** Content Security Policy to prevent XSS.
* **No exposed source maps.** In production builds.

**Modern Standards:**
* **No deprecated APIs.** Replace `document.write`, synchronous XHR, etc.
* **Valid doctype.** Use `<!DOCTYPE html>`.
* **Charset declared.** `<meta charset="UTF-8">` as first element in `<head>`.
* **No browser errors.** Clean console. No CORS issues.

**UX Patterns:**
* **No intrusive interstitials.** Especially on mobile.
* **Clear permission requests.** Only ask when needed, with context.
* **No misleading buttons.** Buttons do what they say.

## Severity levels

| Level | Description | Action |
|-------|-------------|--------|
| **Critical** | Security vulnerabilities, complete failures | Fix immediately |
| **High** | Core Web Vitals failures, major a11y barriers | Fix before launch |
| **Medium** | Performance opportunities, SEO improvements | Fix within sprint |
| **Low** | Minor optimizations, code quality | Fix when convenient |

## Audit output format

When performing an audit, structure findings as:

```markdown
## Audit results

### Critical issues (X found)
- **[Category]** Issue description. File: `path/to/file.js:123`
  - **Impact:** Why this matters
  - **Fix:** Specific code change or recommendation

### High priority (X found)
...

### Summary
- Performance: X issues (Y critical)
- Accessibility: X issues (Y critical)
- SEO: X issues
- Best Practices: X issues

### Recommended priority
1. First fix this because...
2. Then address...
3. Finally optimize...
```

## Quick checklist

### Release checks when relevant
- [ ] Core Web Vitals passing
- [ ] No accessibility errors (axe/Lighthouse)
- [ ] No console errors
- [ ] HTTPS working
- [ ] Meta tags present

### Weekly review
- [ ] Check Search Console for issues
- [ ] Review Core Web Vitals trends
- [ ] Update dependencies
- [ ] Test with screen reader

### Monthly deep dive
- [ ] Full Lighthouse audit
- [ ] Performance profiling
- [ ] Accessibility audit with real users
- [ ] SEO keyword review

## Further checks

For a measured bottleneck consult `performance-optimization` if available.
For canonical or sharing issues consider `fixing-metadata`. The optional HTML
analysis script is standalone-only and cannot verify keyboard behavior.
````

</details>

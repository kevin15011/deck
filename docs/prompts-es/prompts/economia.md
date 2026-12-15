# Economía de código

[Volver al índice](../README.md) · [assets/code-economy.md](../../../crates/host/assets/code-economy.md) · `lifecycle::ECONOMY`

Deck incluye esta guía en cada entrega a architect, apply-fast, apply-deep y quality, incluso al reanudar. También la recibe Quality en el ciclo anterior de revisión. Estas instrucciones orientan al modelo. Los permisos efectivos dependen del entorno de ejecución.

## Traducción

## Economía de código

Usa esta guía al diseñar, implementar o revisar cambios.

### Orden de decisión antes de añadir código

1. Comprueba si la biblioteca estándar o la plataforma ya cubren la necesidad.
2. Busca una función nativa del marco de trabajo o del proyecto.
3. Comprueba si una dependencia existente lo resuelve de forma segura.
4. Busca una solución directa y localizada.
5. Solo entonces escribe el mínimo código necesario que pueda probarse y mantenerse.

### Evita la complejidad innecesaria

- Evita abstracciones no solicitadas, dependencias evitables, código repetitivo por si acaso, envoltorios especulativos y fragmentación para que un cambio parezca menor.
- Prefiere eliminar código cuando sea posible, reutilizar patrones existentes, hacer cambios locales, usar nombres claros y demostrar el comportamiento requerido en límites estables. Sigue las directrices de verificación aplicables.

### Requisitos que prevalecen sobre el tamaño

- Cumple íntegramente la especificación, el diseño y los requisitos explícitos del usuario.
- Conserva la validación de entradas y límites de confianza, autenticación y autorización, manejo de secretos, prevención de inyecciones y seguridad de datos, incluidos cifrado y control de acceso cuando se necesiten.
- Conserva la degradación controlada, los errores informativos y la accesibilidad, incluidos ARIA, navegación por teclado y compatibilidad con lectores de pantalla cuando corresponda.
- Mantén suficiente cobertura de pruebas y código que otros puedan entender y modificar. Retira pruebas obligatorias solo con evidencia y aprobación del usuario.
- Cuando una solución más pequeña comprometa cualquiera de estos requisitos, elige la solución completa y documenta la prioridad dada a la calidad en el artefacto o informe correspondiente.

### Presupuestos orientativos

- Justifica brevemente el alcance en el artefacto o informe correspondiente cuando los cambios estimados superen 400 líneas, afecten a cuatro o más archivos, añadan dependencias o abstracciones, cambien límites de seguridad, datos o API o impliquen una funcionalidad compleja.
- Usa estas señales para orientar la revisión. No imponen límites estrictos ni controles en ejecución por número de líneas, archivos o tamaño de las diferencias.

<details>
<summary>Comparar con el original</summary>

`````text
## Code Economy

Use this guidance when designing, implementing, or reviewing changes.

### Decision ladder before adding code

1. Check whether the standard library or platform already covers the need.
2. Check for a native feature in the framework or project.
3. Check whether an existing dependency safely handles it.
4. Look for a direct, localized solution.
5. Only then write the minimum testable, maintainable code needed.

### Avoid unnecessary complexity

- Avoid unrequested abstractions, avoidable dependencies, just-in-case boilerplate, speculative wrappers, and fragmentation to make a change appear smaller.
- Prefer deleting code where possible, reusing existing patterns, making localized changes, using clear names, and proving required behavior at stable boundaries. Follow the applicable verification guidance.

### Requirements that override size

- Meet the spec, design, and explicit user requirements in full.
- Preserve input and trust-boundary validation, authentication and authorization, secret handling, injection prevention, and data security, including encryption and access control where needed.
- Preserve graceful degradation, informative errors, and accessibility, including ARIA, keyboard navigation, and screen-reader support where applicable.
- Preserve sufficient test coverage and code that others can understand and modify. Retire required tests only with evidence and user approval.
- When a smaller solution would compromise any of these, choose the complete solution and document the quality override in the applicable artifact or report.

### Advisory budgets

- Briefly justify scope in the applicable artifact or report when estimated changes exceed 400 lines, touch four or more files, add dependencies or abstractions, change security, data, or API boundaries, or involve a complex feature.
- Use these signals to inform review. They impose no hard limits or runtime gates on lines, files, or diff size.

`````

</details>

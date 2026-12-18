# Revisión y calidad del código

**Cuándo usar este contenido** — Evaluar un cambio propuesto cuando se le asigne la revisión.

[Índice de instrucciones](../README.md) · [Fuente](../../../crates/host/assets/session-skills.json) · [Licencia del paquete](../../../crates/host/assets/session-skills.LICENSE)

**Entrega bajo demanda.** La habilidad se carga por su identificador.

- Clave en el catálogo — `skills[name="code-review-and-quality"].resources["SKILL.md"].text`
- SHA-256 — `f6052d91ade5fca0fa1884e30f2664197a34085b15be066c4b71debd250f179e`

## Traducción al español

> Traducción asistida por modelos locales. Para comprobar una condición o copiar un literal, consulte el original al final de la página.

**Descripción** — Revisar la corrección, la legibilidad, la arquitectura, la seguridad y el rendimiento de un cambio propuesto.

- `name` — `code-review-and-quality`



## Revisión de código y calidad

### Sinopsis

Aplique los cinco ejes pertinentes al cambio. Siga los requisitos de revisión del proyecto.

**La norma de homologación:** Aprobar un cambio cuando definitivamente mejora la salud general del código, incluso si no es perfecto. El código perfecto no existe — El objetivo es la mejora continua. No bloquee un cambio porque no es exactamente como lo habría escrito. Si mejora la base de código y sigue las convenciones del proyecto, apruébelo.

### Cuándo usar

Para revisiones asignadas de cambios propuestos, incluidas correcciones y refactorizaciones.

### Revisión de los cinco ejes

Cada revisión evalúa el código en estas dimensiones:

#### 1. Corrección

¿El código hace lo que dice hacer?

- ¿Coincide con los requisitos de especificaciones o tareas?
- ¿Se manejan casos de borde (nulo, vacío, valores de límite)?
- ¿Se manejan las rutas de error (no solo la ruta feliz)?
- ¿La evidencia cubre el comportamiento modificado y los límites protegidos?
- ¿Hay errores off-by-one, condiciones de carrera o inconsistencias de estado?

#### 2. Legibilidad y simplicidad

¿Puede otro ingeniero (o agente) entender este código sin que el autor lo explique?

- ¿Los nombres son descriptivos y consistentes con las convenciones del proyecto? (Sin `temp`, `data`, `result` sin contexto)
- ¿El flujo de control es directo (evitar ternarios anidados, devoluciones de llamada profundas)?
- ¿El código está organizado lógicamente (código relacionado agrupado, límites claros del módulo)?
- ¿Hay algún truco "inteligente" que deba simplificarse?
- **¿Se puede hacer en menos líneas?** (1000 líneas donde 100 es suficiente es un fallo)
- **¿Las abstracciones ganan su complejidad?** (No generalice hasta el tercer caso de uso)
- ¿Ayudarían los comentarios a aclarar la intención no obvia? (Pero no comentes el código obvio).
- ¿Hay artefactos de código muerto: variables sin opción ( `_unused` ), cuñas de compensación hacia atrás o comentarios de `// removed`?

#### 3. Arquitectura

¿El cambio se ajusta al diseño del sistema?

- ¿Sigue los patrones existentes o introduce uno nuevo? Si es nuevo, ¿está justificado?
- ¿Mantiene los límites limpios del módulo?
- ¿Hay duplicación de código que debería compartirse?
- ¿Las dependencias fluyen en la dirección correcta (sin dependencias circulares)?
- ¿Es apropiado el nivel de abstracción (no sobre-ingeniería, no demasiado acoplado)?

#### 4. Seguridad

Para obtener información detallada sobre la seguridad, consulte `security-and-hardening` . ¿El cambio introduce vulnerabilidades?

- ¿La entrada del usuario está validada y desinfectada?
- ¿Se mantienen los secretos fuera del código, los registros y el control de versiones?
- ¿Se comprueba authentication/authorization donde se necesita?
- ¿Las consultas SQL están parametrizadas (sin concatenación de cadenas)?
- ¿Están codificadas las salidas para evitar XSS?
- ¿Son dependencias de fuentes confiables sin vulnerabilidades conocidas?
- ¿Los datos de fuentes externas (API, registros, contenido de usuario, archivos de configuración) se tratan como no confiables?
- ¿Se validan los flujos de datos externos en los límites del sistema antes de su uso en lógica o renderización?

#### 5. Rendimiento

Para obtener información detallada sobre la creación de perfiles y la optimización, consulte `performance-optimization` . ¿El cambio introduce problemas de rendimiento?

- ¿Algún patrón de consulta N +1?
- ¿Algún bucle sin límites o búsqueda de datos sin restricciones?
- ¿Alguna operación sincrónica que debería ser asíncrona?
- ¿Alguna re-renderización innecesaria en componentes UI?
- ¿Falta alguna paginación en los puntos finales de la lista?
- ¿Algún objeto grande creado en caminos calientes?

### Cambiar tamaño

Los cambios pequeños y enfocados son más fáciles de revisar, más rápidos de fusionar y más seguros de implementar. Apunta a estos tamaños:

```
~ 100 líneas cambiadas   → Bien. Revisable en una sola sesión.
~ 300 líneas cambiadas   → Aceptable si es un solo cambio lógico.
~ 1000 líneas cambiadas  → Demasiado grande. Divide.
```

**Lo que cuenta como "un cambio":** Una única modificación autónoma que aborda una cosa, incluye pruebas relacionadas y mantiene el sistema funcional después de la presentación. Una parte de una característica — No toda la característica.

**Estrategias de división cuando un cambio es demasiado grande:**

| Estrategia | ¿Cómo | Cuando |
|----------|-----|------|
| **Pila** | Envíe un pequeño cambio, comience el siguiente basado en él | Dependencias secuenciales |
| **Por grupo de archivos** | Cambios separados para grupos que necesitan diferentes revisores | Preocupaciones transversales |
| **Horizontal** | Primero crea code/stubs compartido y luego consumidores | Arquitectura en capas |
| **Vertical** | Romper en porciones más pequeñas de pila completa de la función | Trabajo de características |

**Cuando se aceptan cambios importantes:** Completar las eliminaciones de archivos y la refactorización automatizada donde el revisor solo necesita verificar la intención, no todas las líneas.

**Separar el refactoring del trabajo de características.** Un cambio que refactoriza el código existente y agrega un nuevo comportamiento es dos cambios. — presentarlas por separado. Las pequeñas limpiezas (cambio de nombre variable) se pueden incluir a discreción del revisor.

### Cambiar descripciones

Cada cambio necesita una descripción que se mantenga sola en el historial de control de versiones.

**Primera línea:** Corto, imperativo, independiente. "Eliminar el RPC de FizzBuzz" no "Eliminar el RPC de FizzBuzz". Debe ser lo suficientemente informativo para que alguien que busca el historial pueda entender el cambio sin leer la diferencia.

**Cuerpo:** Qué está cambiando y por qué. Incluir contexto, decisiones y razonamiento no visibles en el código en sí. Enlace a números de error, resultados de referencia o documentos de diseño cuando sea relevante. Reconocer las deficiencias del enfoque cuando existen.

**Anti-patrones:** "Fix bug", "Fix build", "Add patch", "Moving code from A to B", "Phase 1", "Add convenience functions".

### Proceso de revisión

#### Paso 1: Entender el contexto

Antes de mirar el código, entienda la intención:

```
- ¿Qué es lo que está tratando de lograr este cambio?
- ¿Qué especificaciones o tareas implementa?
- ¿Cuál es el cambio de comportamiento esperado?
```

#### Paso 2. Revise primero la evidencia

Aplique `deck-verification` si está disponible. Para cambios de texto o formato, acepte un validador adecuado. Para cambios de comportamiento, examine las pruebas pertinentes.

```
- ¿Existen pruebas para el cambio?
- ¿Prueban el comportamiento (no los detalles de implementación)?
- ¿Están cubiertos los casos de borde?
- ¿Las pruebas tienen nombres descriptivos?
- ¿Las pruebas se producirían una regresión si el código cambiara?
```

#### Paso 3: Revisar la implementación

Recorre el código con los cinco ejes en mente:

```
Para cada archivo cambiado:
1. Corrección: ¿Este código hace lo que la prueba dice que debería hacer?
2. Legibilidad: ¿Puedo entender esto sin ayuda?
3. Arquitectura: ¿Se ajusta al sistema?
4. Seguridad: ¿Alguna vulnerabilidad?
5. Rendimiento: ¿Algún cuello de botella?
```

#### Paso 4 : Categorizar hallazgos

Etiqueta cada comentario con su severidad para que el autor sepa lo que se requiere vs opcional:

| Prefijo | Significado | Autor Acción |
|--------|---------|---------------|
| *(no prefix)* | Cambio requerido | Debe dirigirse antes de fusionar |
| **Crítica:** | Los bloques se fusionan | Vulnerabilidad de seguridad, pérdida de datos, funcionalidad rota |
| **Nit:** | Menores, opcional | El autor puede ignorar — formato, preferencias de estilo |
| **Opcional:** / **Considere:** | Sugerencia | Vale la pena considerar pero no es necesario |
| **FYI** | Información solamente | No se necesita ninguna acción — contexto para futuras referencias |

Esto evita que los autores traten todos los comentarios como obligatorios y pierdan el tiempo en sugerencias opcionales.

#### Paso 5 : Verificar la verificación

Compruebe la evidencia aplicable a esta versión candidata.

```
- ¿Qué pruebas se realizaron?
- ¿La construcción pasó?
- ¿Se ha probado el cambio manualmente?
- ¿Hay capturas de pantalla para los cambios UI?
- ¿Hay una comparación before/after?
```

### Patrón de revisión de múltiples modelos

Solo el Lead puede programar una revisión independiente autorizada en Deck. El siguiente ejemplo muestra cómo repartir las responsabilidades.

```
El modelo A escribe el código
    │
    ▼
Modelo B revisiones para la corrección y la arquitectura
    │
    ▼
El modelo A aborda la retroalimentación
    │
    ▼
El ser humano hace la llamada final
```

Esto atrapa problemas que un solo modelo podría perder — diferentes modelos tienen diferentes puntos ciegos.

**Ejemplo de solicitud para un agente de revisión:**
```
Revise este cambio de código para ver si es correcto, seguro y si se adhiere a
nuestras convenciones de proyecto. La especificación dice [X]. El cambio debe ser [Y].
Marca cualquier problema como crítico, importante o sugerente.
```

### Mantenimiento y eliminación de código muerto

Después de cualquier cambio de refactorización o implementación, compruebe si hay código huérfano:

1. Identificar código que ahora es inalcanzable o no utilizado
2. Enumerarlo explícitamente
3. **Pregunte antes de borrar:** "¿Debo eliminar estos elementos que no se usan ahora: [lista]?"

No dejes código muerto por ahí — Confunde a futuros lectores y agentes. Pero no borres en silencio cosas de las que no estás seguro. En caso de duda, pregunte.

```
DEAD CODE IDENTIFIED:
- formatLegacyDate () en src/utils/date.ts — sustituido por formatDate ()
- Componente de OldTaskCard en src/components / — reemplazado por TaskCard
- LEGACY_API_URL constante en src/config.ts — No quedan referencias
→ ¿Seguro de quitarlos?
```

### Velocidad de revisión

Las revisiones lentas bloquean equipos enteros. El costo de cambiar de contexto para revisar es menor que el costo de espera impuesto a otros.

- **Responder en un día laboral** — Este es el máximo, no el objetivo
- **Cadencia ideal:** Responder poco después de que llegue una solicitud de revisión, a menos que se centre en la codificación enfocada. Un cambio típico debe completar múltiples rondas de revisión en un solo día.
- **Priorizar respuestas individuales rápidas** sobre la rápida aprobación final. La retroalimentación rápida reduce la frustración incluso si se necesitan varias rondas
- **Cambios grandes:** Pídele al autor que los divida en lugar de revisar un conjunto de cambios masivo.

### Manejo de desacuerdos

Al resolver disputas de revisión, aplique esta jerarquía:

1. **Datos técnicos y datos** Anular opiniones y preferencias
2. **Guías de estilo** son la autoridad absoluta en asuntos de estilo
3. **Diseño de software** Debe ser evaluado en base a principios de ingeniería, no a preferencias personales.
4. **Consistencia de código** es aceptable si no degrada la salud general

**No aceptes "Lo limpiaré más tarde".** La experiencia muestra que la limpieza diferida rara vez ocurre. Requiere limpieza antes de la presentación a menos que sea una emergencia genuina. Si los problemas que lo rodean no se pueden abordar en este cambio, es necesario presentar un error con autoasignación.

### Honestidad en la revisión

Al revisar el código — ya sea escrito por usted, otro agente o un ser humano:

- **No selles la goma.** "LGTM" sin evidencia de revisión no ayuda a nadie.
- **No suavicen los problemas reales.** "Esto podría ser una preocupación menor" cuando es un error que afectará la producción es deshonesto.
- **Cuantificar los problemas cuando sea posible.** "Esta consulta N +1 agregará ~ 50ms por elemento en la lista" es mejor que "esto podría ser lento".
- **Rechazar los enfoques con problemas claros.** La sicofanía es un modo de falla en las revisiones. Si la implementación tiene problemas, dígalo directamente y proponga alternativas.
- **Acepta la anulación con gracia.** Si el autor tiene un contexto completo y no está de acuerdo, aplazar su juicio. Comentario en El código, no las personas — Reformular las críticas personales para centrarse en el código en sí.

### Disciplina de dependencia

Parte de la revisión del código es la revisión de dependencias:

**Antes de agregar cualquier dependencia:**
1. ¿La pila existente resuelve esto? (A menudo lo hace).
2. ¿Qué tan grande es la dependencia? (Verifique el impacto del paquete).
3. ¿Se mantiene activamente? (Compruebe el último commit, problemas abiertos).
4. ¿Tiene vulnerabilidades conocidas? ( `npm audit` )
5. ¿Cuál es la licencia? (Debe ser compatible con el proyecto).

**Artículo:** Prefiere la biblioteca estándar y las utilidades existentes a las nuevas dependencias. Toda dependencia es una responsabilidad.

### La lista de verificación de revisión

```markdown
## Comentario: [ Título PR/Change ]

### Contexto
- [ ] Entiendo lo que este cambio hace y por qué

### Corrección
- [ ] Cambiar los requisitos de spec/task
- [ ] Casos perimetrales manejados
- [ ] Rutas de error manejadas
- [ ] La evidencia cubre el comportamiento o el artefacto modificado

### Legibilidad
- [ ] Los nombres son claros y consistentes
- [ ] La lógica es sencilla
- [ ] Sin complejidad innecesaria

### Arquitectura
- [ ] Sigue los patrones existentes
- [ ] Sin acoplamientos ni dependencias innecesarios
- [ ] Nivel de abstracción apropiado

### Seguridad
- [ ] No hay secretos en el código
- [ ] Entrada validada en los límites
- [ ] Sin vulnerabilidades de inyección
- [ ] Controles de autenticación en su lugar
- [ ] Fuentes de datos externas tratadas como no confiables

### Rendimiento
- [ ] No N +1 patrones
- [ ] Sin operaciones ilimitadas
- [ ] Paginación en los extremos de la lista

### Verificación
- [ ] La versión candidata supera las comprobaciones aplicables
- [ ] La compilación finaliza correctamente
- [ ] Verificación manual realizada (si corresponde)

### Veredicto
- [ ] **Aprobar** — Listo para fusionar
- [ ] **Solicitar cambios** — Los problemas deben ser abordados
```
### Vea también

Use `security-and-hardening` o `performance-optimization` cuando estén disponibles si algún hallazgo exige una investigación más profunda.

### Justificaciones habituales

| Racionalización | Realidad |
|---|---|
| "Funciona, eso es lo suficientemente bueno" | El código de trabajo que es ilegible, inseguro o arquitectónicamente incorrecto crea una deuda que se compone. |
| "Lo escribí, así que sé que es correcto" | Los autores son ciegos a sus propias suposiciones. Cada cambio se beneficia de otro par de ojos. |
| "Lo limpiaremos más tarde" | Más tarde nunca llega. La revisión es la puerta de calidad — Lo usaré. Requiere limpieza antes de fusionar, no después. |
| "El código generado por AI probablemente esté bien" | El código AI necesita más escrutinio, no menos. Es seguro y plausible, incluso cuando está equivocado. |
| «Las pruebas pasan, así que está bien» | El éxito de las pruebas por sí solo no basta para concluir la revisión. Pueden quedar problemas de arquitectura, seguridad o legibilidad. |

### Señales de alerta

- PRs fusionados sin ninguna revisión
- Revisar que solo comprueba si las pruebas pasan (ignorando otros ejes)
- "LGTM" sin evidencia de revisión real
- Cambios sensibles a la seguridad sin revisión centrada en la seguridad
- Grandes relaciones públicas que son "demasiado grandes para revisarlas correctamente" (dividirlas)
- Faltan pruebas de regresión para corregir errores reproducibles o proteger el riesgo; no solicite pruebas de prosa, marcado, estilos, constantes, pases o contenido generado (ver verificación de mazo)
- Revisar comentarios sin etiquetas de severidad — No está claro qué se requiere vs opcional
- Aceptar "Lo arreglaré más tarde" — nunca sucede

### Verificación

Después de la revisión se completa:

- [ ] Todos los problemas críticos están resueltos
- [ ] Todos los asuntos importantes se resuelven o se aplazan explícitamente con justificación
- [ ] La versión candidata supera las comprobaciones aplicables
- [ ] La compilación finaliza correctamente
- [ ] La historia de verificación está documentada (qué cambió, cómo se verificó)

## Original para cotejo

<details>
<summary>Comparar con el texto original íntegro</summary>

````text
---
name: code-review-and-quality
description: Review a proposed change for correctness, readability, architecture, security and performance.
---

# Code Review and Quality

## Overview

Use the five axes relevant to the change. Follow project review requirements.

**The approval standard:** Approve a change when it definitely improves overall code health, even if it isn't perfect. Perfect code doesn't exist — the goal is continuous improvement. Don't block a change because it isn't exactly how you would have written it. If it improves the codebase and follows the project's conventions, approve it.

## When to Use

For assigned reviews of proposed changes, including fixes and refactors.

## The Five-Axis Review

Every review evaluates code across these dimensions:

### 1. Correctness

Does the code do what it claims to do?

- Does it match the spec or task requirements?
- Are edge cases handled (null, empty, boundary values)?
- Are error paths handled (not just the happy path)?
- Does the evidence cover the changed behavior and protected boundaries?
- Are there off-by-one errors, race conditions, or state inconsistencies?

### 2. Readability & Simplicity

Can another engineer (or agent) understand this code without the author explaining it?

- Are names descriptive and consistent with project conventions? (No `temp`, `data`, `result` without context)
- Is the control flow straightforward (avoid nested ternaries, deep callbacks)?
- Is the code organized logically (related code grouped, clear module boundaries)?
- Are there any "clever" tricks that should be simplified?
- **Could this be done in fewer lines?** (1000 lines where 100 suffice is a failure)
- **Are abstractions earning their complexity?** (Don't generalize until the third use case)
- Would comments help clarify non-obvious intent? (But don't comment obvious code.)
- Are there dead code artifacts: no-op variables (`_unused`), backwards-compat shims, or `// removed` comments?

### 3. Architecture

Does the change fit the system's design?

- Does it follow existing patterns or introduce a new one? If new, is it justified?
- Does it maintain clean module boundaries?
- Is there code duplication that should be shared?
- Are dependencies flowing in the right direction (no circular dependencies)?
- Is the abstraction level appropriate (not over-engineered, not too coupled)?

### 4. Security

For detailed security guidance, see `security-and-hardening`. Does the change introduce vulnerabilities?

- Is user input validated and sanitized?
- Are secrets kept out of code, logs, and version control?
- Is authentication/authorization checked where needed?
- Are SQL queries parameterized (no string concatenation)?
- Are outputs encoded to prevent XSS?
- Are dependencies from trusted sources with no known vulnerabilities?
- Is data from external sources (APIs, logs, user content, config files) treated as untrusted?
- Are external data flows validated at system boundaries before use in logic or rendering?

### 5. Performance

For detailed profiling and optimization, see `performance-optimization`. Does the change introduce performance problems?

- Any N+1 query patterns?
- Any unbounded loops or unconstrained data fetching?
- Any synchronous operations that should be async?
- Any unnecessary re-renders in UI components?
- Any missing pagination on list endpoints?
- Any large objects created in hot paths?

## Change Sizing

Small, focused changes are easier to review, faster to merge, and safer to deploy. Target these sizes:

```
~100 lines changed   → Good. Reviewable in one sitting.
~300 lines changed   → Acceptable if it's a single logical change.
~1000 lines changed  → Too large. Split it.
```

**What counts as "one change":** A single self-contained modification that addresses one thing, includes related tests, and keeps the system functional after submission. One part of a feature — not the whole feature.

**Splitting strategies when a change is too large:**

| Strategy | How | When |
|----------|-----|------|
| **Stack** | Submit a small change, start the next one based on it | Sequential dependencies |
| **By file group** | Separate changes for groups needing different reviewers | Cross-cutting concerns |
| **Horizontal** | Create shared code/stubs first, then consumers | Layered architecture |
| **Vertical** | Break into smaller full-stack slices of the feature | Feature work |

**When large changes are acceptable:** Complete file deletions and automated refactoring where the reviewer only needs to verify intent, not every line.

**Separate refactoring from feature work.** A change that refactors existing code and adds new behavior is two changes — submit them separately. Small cleanups (variable renaming) can be included at reviewer discretion.

## Change Descriptions

Every change needs a description that stands alone in version control history.

**First line:** Short, imperative, standalone. "Delete the FizzBuzz RPC" not "Deleting the FizzBuzz RPC." Must be informative enough that someone searching history can understand the change without reading the diff.

**Body:** What is changing and why. Include context, decisions, and reasoning not visible in the code itself. Link to bug numbers, benchmark results, or design docs where relevant. Acknowledge approach shortcomings when they exist.

**Anti-patterns:** "Fix bug," "Fix build," "Add patch," "Moving code from A to B," "Phase 1," "Add convenience functions."

## Review Process

### Step 1: Understand the Context

Before looking at code, understand the intent:

```
- What is this change trying to accomplish?
- What spec or task does it implement?
- What is the expected behavior change?
```

### Step 2: Review the Evidence First

Apply `deck-verification` when available. Accept a suitable validator for copy or formatting. For behavior changes, examine the applicable tests:

```
- Do tests exist for the change?
- Do they test behavior (not implementation details)?
- Are edge cases covered?
- Do tests have descriptive names?
- Would the tests catch a regression if the code changed?
```

### Step 3: Review the Implementation

Walk through the code with the five axes in mind:

```
For each file changed:
1. Correctness: Does this code do what the test says it should?
2. Readability: Can I understand this without help?
3. Architecture: Does this fit the system?
4. Security: Any vulnerabilities?
5. Performance: Any bottlenecks?
```

### Step 4: Categorize Findings

Label every comment with its severity so the author knows what's required vs optional:

| Prefix | Meaning | Author Action |
|--------|---------|---------------|
| *(no prefix)* | Required change | Must address before merge |
| **Critical:** | Blocks merge | Security vulnerability, data loss, broken functionality |
| **Nit:** | Minor, optional | Author may ignore — formatting, style preferences |
| **Optional:** / **Consider:** | Suggestion | Worth considering but not required |
| **FYI** | Informational only | No action needed — context for future reference |

This prevents authors from treating all feedback as mandatory and wasting time on optional suggestions.

### Step 5: Verify the Verification

Check the applicable evidence for this candidate:

```
- What tests were run?
- Did the build pass?
- Was the change tested manually?
- Are there screenshots for UI changes?
- Is there a before/after comparison?
```

## Multi-Model Review Pattern

Only the Lead can schedule an authorized independent review in Deck. Example division of responsibilities:

```
Model A writes the code
    │
    ▼
Model B reviews for correctness and architecture
    │
    ▼
Model A addresses the feedback
    │
    ▼
Human makes the final call
```

This catches issues that a single model might miss — different models have different blind spots.

**Example prompt for a review agent:**
```
Review this code change for correctness, security, and adherence to
our project conventions. The spec says [X]. The change should [Y].
Flag any issues as Critical, Important, or Suggestion.
```

## Dead Code Hygiene

After any refactoring or implementation change, check for orphaned code:

1. Identify code that is now unreachable or unused
2. List it explicitly
3. **Ask before deleting:** "Should I remove these now-unused elements: [list]?"

Don't leave dead code lying around — it confuses future readers and agents. But don't silently delete things you're not sure about. When in doubt, ask.

```
DEAD CODE IDENTIFIED:
- formatLegacyDate() in src/utils/date.ts — replaced by formatDate()
- OldTaskCard component in src/components/ — replaced by TaskCard
- LEGACY_API_URL constant in src/config.ts — no remaining references
→ Safe to remove these?
```

## Review Speed

Slow reviews block entire teams. The cost of context-switching to review is less than the waiting cost imposed on others.

- **Respond within one business day** — this is the maximum, not the target
- **Ideal cadence:** Respond shortly after a review request arrives, unless deep in focused coding. A typical change should complete multiple review rounds in a single day
- **Prioritize fast individual responses** over quick final approval. Quick feedback reduces frustration even if multiple rounds are needed
- **Large changes:** Ask the author to split them rather than reviewing one massive changeset

## Handling Disagreements

When resolving review disputes, apply this hierarchy:

1. **Technical facts and data** override opinions and preferences
2. **Style guides** are the absolute authority on style matters
3. **Software design** must be evaluated on engineering principles, not personal preference
4. **Codebase consistency** is acceptable if it doesn't degrade overall health

**Don't accept "I'll clean it up later."** Experience shows deferred cleanup rarely happens. Require cleanup before submission unless it's a genuine emergency. If surrounding issues can't be addressed in this change, require filing a bug with self-assignment.

## Honesty in Review

When reviewing code — whether written by you, another agent, or a human:

- **Don't rubber-stamp.** "LGTM" without evidence of review helps no one.
- **Don't soften real issues.** "This might be a minor concern" when it's a bug that will hit production is dishonest.
- **Quantify problems when possible.** "This N+1 query will add ~50ms per item in the list" is better than "this could be slow."
- **Push back on approaches with clear problems.** Sycophancy is a failure mode in reviews. If the implementation has issues, say so directly and propose alternatives.
- **Accept override gracefully.** If the author has full context and disagrees, defer to their judgment. Comment on code, not people — reframe personal critiques to focus on the code itself.

## Dependency Discipline

Part of code review is dependency review:

**Before adding any dependency:**
1. Does the existing stack solve this? (Often it does.)
2. How large is the dependency? (Check bundle impact.)
3. Is it actively maintained? (Check last commit, open issues.)
4. Does it have known vulnerabilities? (`npm audit`)
5. What's the license? (Must be compatible with the project.)

**Rule:** Prefer standard library and existing utilities over new dependencies. Every dependency is a liability.

## The Review Checklist

```markdown
## Review: [PR/Change title]

### Context
- [ ] I understand what this change does and why

### Correctness
- [ ] Change matches spec/task requirements
- [ ] Edge cases handled
- [ ] Error paths handled
- [ ] Evidence covers the changed behavior or artifact

### Readability
- [ ] Names are clear and consistent
- [ ] Logic is straightforward
- [ ] No unnecessary complexity

### Architecture
- [ ] Follows existing patterns
- [ ] No unnecessary coupling or dependencies
- [ ] Appropriate abstraction level

### Security
- [ ] No secrets in code
- [ ] Input validated at boundaries
- [ ] No injection vulnerabilities
- [ ] Auth checks in place
- [ ] External data sources treated as untrusted

### Performance
- [ ] No N+1 patterns
- [ ] No unbounded operations
- [ ] Pagination on list endpoints

### Verification
- [ ] Applicable checks pass for this candidate
- [ ] Build succeeds
- [ ] Manual verification done (if applicable)

### Verdict
- [ ] **Approve** — Ready to merge
- [ ] **Request changes** — Issues must be addressed
```
## See Also

Use `security-and-hardening` or `performance-optimization` when available for findings that need deeper investigation.

## Common Rationalizations

| Rationalization | Reality |
|---|---|
| "It works, that's good enough" | Working code that's unreadable, insecure, or architecturally wrong creates debt that compounds. |
| "I wrote it, so I know it's correct" | Authors are blind to their own assumptions. Every change benefits from another set of eyes. |
| "We'll clean it up later" | Later never comes. The review is the quality gate — use it. Require cleanup before merge, not after. |
| "AI-generated code is probably fine" | AI code needs more scrutiny, not less. It's confident and plausible, even when wrong. |
| "The tests pass, so it's good" | Passing tests alone cannot settle a review. They don't catch architecture problems, security issues, or readability concerns. |

## Red Flags

- PRs merged without any review
- Review that only checks if tests pass (ignoring other axes)
- "LGTM" without evidence of actual review
- Security-sensitive changes without security-focused review
- Large PRs that are "too big to review properly" (split them)
- Missing regression tests for reproducible bug fixes or protected risk; do not request tests for prose, markup, styles, constants, pass-throughs or generated contents (see deck-verification)
- Review comments without severity labels — makes it unclear what's required vs optional
- Accepting "I'll fix it later" — it never happens

## Verification

After review is complete:

- [ ] All Critical issues are resolved
- [ ] All Important issues are resolved or explicitly deferred with justification
- [ ] Applicable checks pass for this candidate
- [ ] Build succeeds
- [ ] The verification story is documented (what changed, how it was verified)
````

</details>

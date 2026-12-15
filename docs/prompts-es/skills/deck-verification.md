# Verificación de cambios en Deck

**Cuándo usar este contenido** — Decidir cómo comprobar un cambio y qué pruebas aportan evidencia útil.

[Índice de instrucciones](../README.md) · [Fuente](../../../crates/host/assets/session-skills.json) · [Licencia del paquete](../../../crates/host/assets/session-skills.LICENSE)

**Entrega bajo demanda.** La habilidad se carga por su identificador.

- Clave en el catálogo — `skills[name="deck-verification"].resources["SKILL.md"].text`
- SHA-256 — `1083aaa6ebfeecf091134e4936e1932f9c530016bb323d152e54f71427fb61f1`

## Traducción al español

> Traducción asistida por modelos locales. Para comprobar una condición o copiar un literal, consulte el original al final de la página.

**Descripción** — Úselo al decidir si verificar un cambio y cómo hacerlo, escribir o revisar pruebas o proponer la retirada de una prueba.

- `name` — `deck-verification`



## Verificación

La verificación es obligatoria. Las pruebas son una herramienta opcional. Elija la comprobación menos costosa que demuestre la propiedad requerida. Tienen prioridad las convenciones del proyecto y la política explícita del usuario. Nunca traslade a otro proyecto los scripts, sufijos de pruebas, estructura de CI, archivo de cuarentena ni límites de recursos del repositorio de Deck.

Aplique los controles del proyecto actual. La verificación en modo independiente no requiere un comprobante de Deck. Conserve las asociaciones de la evidencia de ejecución siempre que el ejecutor activo lo exija.

### Averigüe primero las convenciones del proyecto

1. Lea las instrucciones del proyecto, la guía de contribución, el README y la documentación de desarrollo.
2. Consulte la configuración de CI. Sus comandos determinan los controles obligatorios.
3. Lea los manifiestos y los ejecutores de tareas de los lenguajes y del sistema de compilación.
4. Examine la organización y los nombres de las pruebas y la configuración del framework. Siga los patrones existentes.
5. Busque herramientas que seleccionen las pruebas afectadas y úselas en la entrega si están disponibles.
6. Lea la política de pruebas del proyecto y aplique de forma proporcional los criterios de verificación de Deck.

Omita de la política generada los comandos desconocidos. No los adivine. Si detecta un framework sin convenciones explícitas, use su comando específico para el módulo modificado, su ejecución completa predeterminada cuando proceda y el verificador estático configurado. Identifique cada alternativa con `source: doctrine-default`. Sin herramientas de selección, limite la comprobación al módulo o paquete modificado. No instale herramientas ni añada convenciones sin autorización.

### Cómo elegir la comprobación

0. Averigüe las convenciones.
1. Clasifique el artefacto según la tabla.
2. Basta validar el artefacto si se trata de textos, traducciones, marcado, atributos de plantilla, nombres de clases, estructura de vistas, ajustes o contenido gestionados por un editor, prosa de agentes, constantes, enumeraciones, reexportaciones, delegaciones directas, formato o estilos. No agregue pruebas que fijen esos valores.
3. Empiece por los tipos, siga con la validación estática o de plantillas y después valide el esquema o la sintaxis. Deténgase cuando demuestre la propiedad.
4. Para errores reproducibles en interfaces estables o lógica definida por una especificación, una incidencia o un escenario de aceptación, observe y registre primero el fallo antes de implementar la solución (red-first). En los demás casos use una referencia fiable. No fuerce un fallo inicial para configuración, contenido, conexión de componentes o refactorización.
5. Elija el nivel más bajo que permita observar el comportamiento a través de una interfaz pública. Considere en orden una propiedad, un ejemplo, la integración y una prueba de extremo a extremo.
6. Deduzca el resultado esperado de la intención expresada en la especificación, incidencia o contrato. Nunca lo copie de una ejecución de la implementación. Indique qué regresión detecta la comprobación. Evite contar llamadas, inspeccionar estado privado, exigir un orden interno de llamadas salvo que el contrato lo haga observable o guardar grandes instantáneas de texto.
7. Amplíe primero una prueba existente. Añada casos solo para grupos de entradas o comportamientos distintos.
8. Ejecute los controles de la etapa actual y entregue las evidencias en el formato indicado más adelante.

### Comprobaciones por tipo de artefacto

| Artefacto | Comprobación suficiente de menor coste | Cuándo aporta valor una prueba de comportamiento |
|---|---|---|
| Lógica tipada | Compilador y análisis estático, luego propiedad o caso límite | Ramas, cálculos, analizadores o transiciones de estado que los tipos no demuestran |
| Lógica dinámica | Análisis estático configurado y después un caso límite | Bifurcaciones y resultados ante fallos |
| Componentes de interfaz | Análisis estático o validación de plantilla | Estado, validación, permisos o interacción del usuario. Evite instantáneas del marcado |
| Plantillas y marcado | Validación de plantilla o comprobación de sintaxis y renderizado | Solo interacción independiente. Nunca texto, atributos o clases |
| Estilos | Validador de estilos e inspección visual | Interacciones independientes de las declaraciones de estilo |
| Configuración e infraestructura como código | Esquema, analizador, validación del plan o de las diferencias | Límites operativos que la validación no demuestra |
| Esquemas, migraciones y persistencia | Esquema y comprobaciones de ida y vuelta | Compatibilidad, integridad, transacciones o reversión. Riesgo protegido |
| Flujos de datos | Esquema, invariantes y propiedades | Contratos de transformación, partición y fallo |
| CLI | Análisis estático y luego invocación pública con efectos simulados | Argumentos, códigos de salida y efectos observables |
| API y contratos | Esquema y contrato con efectos simulados | Compatibilidad, errores y autorización. Ejercite la composición predeterminada |
| Contenido de agentes | Secciones, identificadores, bloques protegidos e invariantes de tamaño | Evaluaciones de comportamiento. Nunca aserciones sobre la redacción |
| Artefactos generados | Vigencia del resultado y determinismo del generador | No fije el contenido generado con aserciones |
| Concurrencia y sistemas distribuidos | Planificador o reloj inyectado y controles deterministas de carreras y fallos | Orden, idempotencia, recuperación e integridad |
| Seguridad, autoridad y operaciones destructivas | Casos límite y pruebas negativas | Proteja siempre los resultados de autorización, rechazo y fallo seguro |
| Documentación | Enlaces, estructura y renderizado | Nunca haga aserciones sobre la redacción |

Compruebe la semántica que percibe el usuario cuando forme parte del comportamiento. Por ejemplo, si un diálogo pierde su rol de accesibilidad, la comprobación de comportamiento debe fallar aunque el marcado siga siendo válido.

### Fallo inicial y comprobaciones herméticas

Para un error reproducible, demuestre que la misma comprobación falla en una interfaz pública estable antes de la corrección y pasa después. Si el fallo depende del entorno o no se reproduce, registre el diagnóstico y la verificación efectuada sin inventar una prueba de regresión. Antes de refactorizar, establezca una referencia fiable.

Prefiera el código real a los mocks. Use dobles solo en los límites externos, como procesos, red, reloj o almacenamiento externo. Aísle los directorios temporales, inyecte el tiempo y fije una semilla para la aleatoriedad. No dependa de la red real, del estado compartido del sistema de archivos, de esperas de tiempo real ni del orden de las pruebas. Ejercite la composición predeterminada de producción cuando las fábricas o la inyección de dependencias puedan ocultar una conexión incorrecta.

Use las herramientas existentes del proyecto. Para corregir texto en una plantilla, compruebe sintaxis y renderizado sin añadir aserciones de texto. Para una conversión de ida y vuelta especificada de un analizador, compruebe que la propiedad falla antes de corregirla. Una reexportación tipada requiere comprobar tipos. Un cambio de permisos exige casos límite positivos y negativos.

### Cuándo verificar

| Momento | Responsable | Evidencias |
|---|---|---|
| Durante la edición | Responsable de implementación | Controles específicos y validación estática mínima. Nunca la verificación completa |
| Entrega | Responsable de implementación | Una ejecución por candidato de controles afectados, tipos, lint y validadores de artefactos |
| Review/Verify | Evaluador independiente | Recalcule la identidad, reutilice registros coincidentes y ejecute solo lo pendiente o invalidado. Repita de forma independiente un control específico para riesgos protegidos |
| Candidato final | Responsable asignado al control | Ejecute una sola vez la verificación completa obligatoria. Reutilice resultados de CI solo si coinciden el candidato, las entradas pertinentes y el control |

La independencia exige contrastar los requisitos con su cumplimiento y revisar el criterio que determina el resultado esperado (oráculo). Señale lagunas que afecten a la corrección o a requisitos explícitos. Excluya escenarios imposibles. No pida pruebas para las categorías excluidas. Explique qué protege cada prueba y determine su oráculo de forma independiente de la salida de la implementación.

En delegaciones nativas y sesiones entre ejecutores, integrar un cambio solo acredita su adopción. Antes de citar un informe, recalcule la identidad del candidato en el espacio compartido o deje constancia de que la verificación sigue pendiente. El estado local de un ejecutor no se transfiere entre sesiones. El trabajo concurrente puede modificar el candidato. Compruebe las entradas antes de reutilizar evidencia. No repita todos los controles solo porque cambió el ejecutor, el modelo o el rol. Siguen vigentes los requisitos de autoridad y de vinculación de evidencias del entorno de ejecución. Ninguna explicación escrita permite omitir un control del sistema.

### Identidad del candidato e invalidación

Calcule `candidate: <base>:<tree>` sin modificar el índice real.

1. Obtenga `base` con `git rev-parse HEAD`.
2. Localice el índice con `git rev-parse --git-path index`. Cópielo a una ruta temporal nueva. Si no existe, inicialice un índice alternativo desde HEAD.
3. Desde la raíz del repositorio, asigne a `GIT_INDEX_FILE` la ruta del índice temporal para `git add -A` y `git write-tree`. El árbol incluye cambios en archivos rastreados y archivos nuevos que Git no ignora. Nunca use el índice real para estas operaciones.
4. Al terminar elimine exclusivamente el índice temporal y su propio archivo de bloqueo.
5. Si el entorno de ejecución proporciona `implementationSubjectDigest`, inclúyalo en el informe y respete los requisitos de vinculación de ese valor.

Si falta el control de versiones, falla el cálculo o la actividad concurrente impide una captura estable, no reutilice evidencia. Vuelva a ejecutar los controles necesarios. Capture la identidad antes y después de las comprobaciones. Si cambia, indique la limitación de la evidencia y repita las comprobaciones invalidadas. Estas instrucciones nunca autorizan operaciones destructivas de Git.

Registre comando, fuente, alcance, resultado, duración, candidato y entradas. Cada cambio invalida los registros cuyas entradas incluyan rutas modificadas. Si desconoce las entradas, invalide todos los registros del paquete o módulo afectado. Repita una vez y de manera independiente los controles protegidos pertinentes incluso si el candidato no cambió.

### Formato de las evidencias

```text
Verificación
- <comando> | fuente: instructions|ci|manifest|doctrine-default | alcance: focused|affected|full|protected-reexec | resultado: pass N / fail M (salida c) | duración | candidato: base:tree | entradas: rutas
Pruebas añadidas o modificadas
- <archivo>::<nombre> — protege: comportamiento/regresión | oráculo: especificación/incidencia/contrato | falla si: defecto | fallo previo: observado o innecesario (motivo)
Sin prueba deliberadamente
- <cambio> — cubierto por una comprobación menos costosa | do-not-test: categoría
Pruebas retiradas
- <archivo o bloque> — categoría | evidencia: duración, cobertura duplicada, fallo inducido | lote aprobado
Evidencia reutilizada
- <etapa> ← registro del rol o tarea que produjo la evidencia del candidato
```

### Retirada de pruebas con evidencia

Clasifique cada propuesta. Conserve las pruebas que protegen una interfaz crítica o previenen un incidente conocido. Distinga entre detectores de cambios, pruebas que imitan la implementación, comprobaciones ya cubiertas por los tipos, duplicados, pruebas lentas pero valiosas y pruebas intermitentes. Examine la independencia del oráculo, los fallos que solo detecta esa prueba, el historial de tiempos y fallos y las referencias a incidentes. La lentitud o la intermitencia por sí solas no justifican eliminarla.

Registre el inventario y los tiempos iniciales e identifique la cobertura restante. Si la retirada afecta al entorno de un área protegida, capture la cobertura e introduzca temporalmente un fallo representativo en el límite. Identifique una comprobación que se conserve. Debe fallar con el defecto y pasar tras deshacer exactamente ese cambio temporal. No debilite el control ni sobrescriba trabajo concurrente. Las áreas protegidas incluyen operaciones destructivas de control de versiones, aprobaciones y autoridad, ciclo de vida de sesiones y procesos, publicación e instalación, integridad de datos y seguridad.

Presente un lote acotado con archivos o bloques, categorías, evidencia, ahorro esperado y controles equivalentes que quedarán activos. **Eliminarlo requiere aprobación del usuario para ese lote.** Una aprobación explícita previa sigue siendo válida. Conserve las aserciones de comportamiento. Para pruebas lentas valiosas, prefiera acelerarlas o trasladarlas a un nivel de menor prioridad. Tras una retirada autorizada, ejecute los controles afectados y la verificación final exigida por el proyecto. Compare cobertura protegida y detección de fallos. Informe de cantidades, tiempos, aprobación y riesgos restantes. El cambio debe poder revisarse y revertirse por separado según la política Git del proyecto.

## Original para cotejo

<details>
<summary>Comparar con el texto original íntegro</summary>

````text
---
name: deck-verification
description: Use when deciding whether and how to verify a change, writing or reviewing tests, or proposing test retirement.
---

# Verification

Verification is mandatory; tests are optional tools. Use the cheapest check that proves the required property. Project conventions and explicit user policy come first. Never export Deck's repository scripts, test suffixes, CI layout, quarantine file or budgets to a user project.

Use the current project's gates. Standalone verification needs no Deck receipt.
Preserve runtime evidence bindings whenever the active runner requires them.

## Discover conventions first

1. Read project instructions, contributor guidance, README and developer docs.
2. Read CI configuration. Its commands are the authoritative gate list.
3. Read manifests and task runners for the project's languages and build system.
4. Inspect test layout, naming and framework configuration. Follow existing patterns.
5. Discover affected-selection tooling; use it at handoff when available.
6. Read the project's testing policy. Apply the Deck verification doctrine proportionally.

Unknown commands are omitted from generated policy, not guessed. If conventions are absent but a framework is detected, use its focused invocation on the touched module, its default full invocation when needed, and the configured static checker. Report each fallback as `source: doctrine-default`. Without affected-selection tooling, scope to the touched module or package. Do not install tools or add project conventions without authorization.

## Choose the check

0. Discover conventions.
1. Classify the artifact using the table below.
2. Stop at the artifact validator for copy, translations, markup, template attributes, class names, view structure, editor-managed settings/content, agent prose, constants, enums, re-exports, pass-throughs, formatting or styles. Do not add tests pinning those values.
3. Try types, static/template validation, then schema/parse validation. Stop when the property is proven.
4. Require red-first for reproducible bugs at stable boundaries, or logic specified by a spec/issue/acceptance scenario. Observe and record the failure before implementation. Otherwise use a trustworthy baseline; do not manufacture RED for configuration, content, wiring or refactors.
5. Select the lowest level observing behavior through a public boundary: property, example, integration, then e2e.
6. Derive expected results from intent (spec, issue, contract), never a captured run of the implementation. State what regression the check protects. Avoid call counts, private state, internal call order unless contractually observable, and large text snapshots.
7. Extend an existing test first. Add cases only for distinct behavior or input partitions.
8. Run checks for the current moment and return the evidence contract below.

## Artifact table

| Artifact | Cheapest sufficient check | When a behavior test adds value |
|---|---|---|
| Typed logic | Compiler and static checks, then property or boundary example | Branches, calculations, parsers or state transitions that types cannot prove |
| Dynamic logic | Configured static checks, then boundary example | Branching logic and failure outcomes |
| UI components | Static/template checks | User-level state, validation, permissions or interaction; no markup snapshots |
| Templates/markup | Template validator or parse/render check | Separate interactive behavior only; never text, attributes or classes |
| Styles | Style validator and visual inspection | Separate interaction behavior, not declarations |
| Config/IaC | Schema, parser, plan/diff validator | Operational boundaries that validation cannot prove |
| Schemas/migrations/persistence | Schema and round-trip checks | Compatibility, integrity, transaction or rollback contracts; protected risk |
| Data pipelines | Schema, invariants and property checks | Transformation, partition and failure contracts |
| CLI | Static checks, then public invocation with fake effects | Arguments, exit codes and observable effects |
| APIs/contracts | Schema and contract checks with fake effects | Compatibility, error and authorization boundaries; exercise default composition |
| Agent content | Sections, IDs, protected blocks and size invariants | Behavior through evals, never prose assertions |
| Generated artifacts | Generator freshness/determinism | No assertions pinning generated contents |
| Concurrency/distributed | Injected scheduler/clock, deterministic race/fault checks | Ordering, idempotency, recovery and integrity |
| Security/authority/destructive operations | Boundary examples and negative tests | Always protect permission, rejection and safe failure outcomes |
| Docs | Links, structure and rendering | Never prose assertions |

Check user-facing semantics when they are part of behavior. For example, a dialog losing its accessible role should fail a behavior check even when the markup still parses.

## Red-first and hermetic checks

For a reproducible bug, prove it fails at the stable public boundary before fixing it; prove that same check passes afterward. For an environment-specific or non-reproducible fault, record diagnostic evidence and the verification performed rather than inventing a regression test. For a refactor, establish a trustworthy baseline before edits.

Prefer real code over mocks. Use fakes only at external edges such as process, network, clock or external storage. Use isolated temporary directories, injected time and seeded randomness; never rely on live network, shared filesystem state, wall-clock sleeps or test ordering. Exercise the default production composition when factories or dependency injection could hide a wiring defect.

Examples: a template copy correction needs a parse/render check and no new text assertion; a specified parser round-trip gets a failing property check before the fix; a typed re-export needs typechecking; a permission change needs positive and negative boundary tests. Use each project's existing tools for these examples.

## Verification moments

| Moment | Owner | Evidence |
|---|---|---|
| Edit loop | Implementation owner | Focused checks and cheapest static validation; never the full gate |
| Handoff | Implementation owner | Affected checks, typecheck/lint and artifact validators once for the candidate |
| Review/Verify | Independent evaluator | Recompute candidate; reuse matching records; run missing or invalidated inputs only; one independent targeted re-execution for protected risk |
| Final candidate | Assigned gate owner | Required full gate once; reuse CI only when candidate, relevant inputs and gate match |

Review independence comes from compliance mapping and oracle review. Flag gaps affecting correctness or stated requirements, not impossible scenarios. Do not request tests for the do-not-test list. Explain what each test protects and derive its oracle independently of implementation output.

In native delegation and cross-runner sessions, integration records adoption, not verification. Before citing a report, recompute its candidate identity in the shared workspace or record verification pending. Runner-local state does not cross the session boundary. Concurrent work can change the candidate; match evidence inputs before reuse. Do not duplicate full gates simply because the runner, model or role changed. Runtime-required authority and evidence bindings still apply; prose never bypasses a control-plane gate.

## Candidate identity and invalidation

Compute `candidate: <base>:<tree>` without modifying the real index:

1. Read `base` with `git rev-parse HEAD`.
2. Locate the current index with `git rev-parse --git-path index`. Copy it to a fresh temporary path. If no index exists, initialize an alternate index from HEAD.
3. Set `GIT_INDEX_FILE` to that temporary index for `git add -A` and `git write-tree`, from the repository root. The resulting tree covers tracked changes and untracked non-ignored files. Never set it to the real index.
4. Delete only the temporary index and its own temporary lock file after completion.
5. When the runtime provides it, report the `implementationSubjectDigest` and preserve its binding requirements.

No VCS, failed computation or unstable concurrent capture means no reuse: consumers rerun needed checks. Capture before and after checks; if identity changes during execution, qualify the evidence and rerun invalidated inputs. Never treat this recipe as authorization for destructive Git operations.

An evidence record contains command, source, scope, result, duration, candidate and inputs. A delta invalidates records whose inputs intersect changed paths. Unknown inputs invalidate all records for the touched package/module. Protected checks receive one independent targeted re-execution even on an unchanged candidate.

## Evidence contract

```text
Verification
- <command> | source: instructions|ci|manifest|doctrine-default | scope: focused|affected|full|protected-reexec | result: pass N / fail M (exit c) | duration | candidate: base:tree | inputs: paths
Tests added/changed
- <file>::<name> — protects: behavior/regression; oracle: spec/issue/contract; fails if: fault; red-first: observed or not required (reason)
Deliberately not tested
- <change> — covered by cheaper check | do-not-test: category
Retired
- <file or block> — category; evidence: runtime, duplicate coverage, fault probe; approved: batch
Reused evidence
- <stage> ← producer role/task record for candidate
```

## Retire with evidence

Classify each proposed retirement: protected boundary/incident guard (keep), change-detector, implementation-mirroring, type-redundant, duplicate, slow-but-valuable or flaky. Examine independent oracle, unique fault detection, runtime/failure history and incident references. Slow or flaky alone is not grounds for deletion.

Record the before inventory and timing; identify remaining coverage. For protected-adjacent retirement, capture coverage and inject a temporary representative fault at the boundary. The named remaining check must fail under that fault and pass after restoring exactly the temporary change. Do not weaken it or overwrite concurrent work. Protected areas include destructive VCS, approvals/authority, session/process lifecycle, release/install, data integrity and security.

Present a bounded batch with files/blocks, categories, evidence, expected savings and equivalent remaining checks. Deletion needs user approval of that batch; existing explicit approval remains valid. Keep behavioral assertions. Prefer speed fixes or demotion for valuable slow tests. After authorized retirement, run affected checks and the project's required final gate; compare protected coverage and fault detection. Report counts, timing, approval and remaining risks. Keep the change independently reviewable and revertible under the project's Git policy.
````

</details>

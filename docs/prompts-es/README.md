# Qué instrucciones recibe la IA en Deck

Para revisar una decisión de un agente, empezá por **su rol**, seguí con **el mensaje de la tarea** y después mirá **el runner**. Cada página incluye la traducción, las condiciones de uso y el original desplegable para comparar. Los enlaces a código apuntan a la versión del repositorio que estés leyendo.

[Roles](#roles) · [Runners](#runners) · [Prompts](#prompts) · [Skills](#skills) · [Herramientas](#herramientas) · [Alcance](#alcance)

## Por dónde empezar

| Si querés entender… | Qué conviene comparar |
|---|---|
| Por qué Quality en Antigravity no ejecuta pruebas | [Rol Quality](roles/quality.md) → [aviso de terminal deshabilitada](prompts/antigravity-sin-shell.md) → [control efectivo de comandos](../../crates/host/src/agy_member.rs#L276). Aunque se quite el aviso, el control de permisos sigue vigente. |
| Por qué Lead delega o pide una confirmación | [Rol Lead](roles/lead.md) → [miembros disponibles](prompts/miembros.md) → [delegación](herramientas/deck_delegate.md) y [solicitud de permiso](herramientas/deck_approve.md). |
| Qué recibe un especialista de una tarea anterior | [Entrega](prompts/entrega.md) → [informe accesible al miembro](herramientas/miembro-deck_task_result.md) → [orientación en vivo](prompts/orientacion.md). |
| Qué pasa al reanudar una conversación | [Continuidad](prompts/continuidad.md) → [reconstrucción del contexto](prompts/recapitulacion.md) → [aviso de resultado](prompts/resultado-encolado.md). El aviso de una tarea terminada no aporta un permiso nuevo. |
| Por qué se repite una regla o se carga más contexto | Compará los bloques comunes de los [roles](#roles), la [guía compartida](prompts/habilidades.md), la [economía de código](prompts/economia.md) y el contenido de la [skill solicitada](herramientas/deck_skill_load.md). |

## Roles

Deck [selecciona el texto del rol](../../crates/host/src/session_roles.rs#L193) y añade la [guía común y el índice de habilidades](prompts/habilidades.md). El campo `agentBody` es la base. En cada inicio se usa el rol elegido, no los seis juntos.

| Rol | Función principal |
|---|---|
| [Lead](roles/lead.md) | Coordina el trabajo, decide la ruta y responde al usuario. |
| [Investigate](roles/investigate.md) | Rastrea comportamientos y busca causas con evidencia. |
| [Architect](roles/architect.md) | Resuelve decisiones de diseño, contratos y secuencias. |
| [Apply Fast](roles/apply-fast.md) | Implementa cambios con patrones conocidos. |
| [Apply Deep](roles/apply-deep.md) | Implementa cambios complejos de sistemas o algoritmos. |
| [Quality](roles/quality.md) | Revisa una versión candidata de forma independiente. |

**Ejemplo de lectura.** Al delegar una revisión en Quality con Antigravity, el agente recibe su rol, la guía común y la [política del miembro](prompts/politica-miembro.md). La [entrega](prompts/entrega.md) incorpora la [economía de código](prompts/economia.md). Si el proyecto es de confianza se agrega el [directorio de trabajo](prompts/antigravity-rutas.md). Si el rol carece de terminal se agrega el [aviso correspondiente](prompts/antigravity-sin-shell.md). El cuerpo de [verificación](skills/deck-verification.md) se entrega cuando el agente lo solicita.

## Runners

| Runner | Lead | Especialista | Inicio y reanudación |
|---|---|---|---|
| [Codex](../../crates/host/src/native/prepare.rs#L273) | Rol, continuidad y [lista del equipo](prompts/miembros.md). | [Rol y política de orientación](prompts/composicion-miembro.md) más el encargo. | Deck configura `developerInstructions` al iniciar o reanudar el hilo. [Las notas de capacidad](prompts/codex-composicion.md) dependen de la configuración y las comprobaciones del host. |
| [Claude Code](../../crates/host/bridge/claude.ts#L304) | Añade la [ruta directa](prompts/claude-directa.md) al rol, continuidad y lista del equipo. | [El miembro](../../crates/host/src/claude_member.rs#L160) recibe su rol, la política de orientación y el encargo. | El puente añade instrucciones al preajuste de Claude. El arranque evalúa escritura, Bash y YOLO. [Las instrucciones](../../crates/host/src/claude.rs#L474) dependen de los permisos de ese lanzamiento. |
| [Antigravity](../../crates/host/src/agy.rs#L490) | La lista inicial se complementa con un [aviso sobre la lista vigente](prompts/antigravity-miembros.md). | El rol y la política de orientación se combinan con [prefijos del encargo](../../crates/host/src/agy_member.rs#L327) según confianza y terminal. | `session/new` añade instrucciones al prompt del sistema. `session/resume` omite ese añadido. Los prefijos del encargo vuelven a aplicarse. |
| [OpenCode](../../crates/host/src/connected_opencode/runtime.rs#L493) | Rol con guía compartida, continuidad y [límites de auxiliares](prompts/opencode-limites.md). | La misma [composición](prompts/opencode-composicion.md) con el rol elegido y la entrega de la tarea. | El prompt está en la configuración del agente. [El campo system del mensaje](../../crates/host/src/connected_opencode/execution.rs#L296) puede estar vacío. El contexto de la conversación se trata por separado. |

**Una instrucción y un permiso se revisan en lugares distintos.** Para auditar límites efectivos de ejecución, consultá los controles de [Codex](../../crates/host/src/native/prepare.rs#L68), [Claude](../../crates/host/src/claude_member.rs#L191), [Antigravity](../../crates/host/src/agy_member.rs#L276) y [OpenCode](../../crates/host/src/connected_opencode/runtime.rs#L451). La disponibilidad de Web Terminal para una persona es una configuración independiente.

## Prompts

Las 57 páginas siguientes separan textos comunes, plantillas variables y variantes de otros modos. Los marcadores como `{instructions}` o `{}` representan valores que Deck sustituye al ejecutar la tarea. Los títulos y notas de lectura son editoriales.

### Instrucciones compartidas y entrega

- [Delegación y carga de habilidades](prompts/habilidades.md)
- [Continuidad y resultados](prompts/continuidad.md)
- [Miembros configurados](prompts/miembros.md)
- [Composición del rol de especialista](prompts/composicion-miembro.md)
- [Autoría de la orientación](prompts/politica-miembro.md)
- [Entrega de una tarea](prompts/entrega.md)
- [Economía de código](prompts/economia.md)
- [Orientación en vivo](prompts/orientacion.md)

### Historial y resultados

- [Historial público original](prompts/historial-original.md)
- [Antecedentes de una tarea original](prompts/tarea-original.md)
- [Recuperación de la conversación](prompts/recapitulacion.md)
- [Aviso de resultado en cola](prompts/resultado-encolado.md)
- [Aviso de resultado actualizado](prompts/resultado-actual.md)

### Codex

- [Auxiliar de Deck no disponible](prompts/codex-cbm-ausente.md)
- [Índice gestionado desactivado](prompts/codex-cbm-desactivado.md)
- [Configuración personal del grafo](prompts/codex-cbm-personal.md)
- [Control de vigencia del grafo](prompts/codex-cbm-proteccion.md)
- [Grafo desactivado por el proyecto](prompts/codex-cbm-proyecto.md)
- [Vigencia del grafo desconocida](prompts/codex-cbm-vigencia.md)
- [Composición de las instrucciones de Codex](prompts/codex-composicion.md)
- [Context Mode no disponible](prompts/codex-contexto.md)
- [Referencia de entrada en Codex](prompts/codex-entrada.md)
- [Herramientas externas en Codex](prompts/codex-externas.md)
- [Contexto reconstruido en Codex](prompts/codex-historial.md)
- [Reescritura de comandos verificada](prompts/codex-hook.md)
- [Uso explícito de RTK en Codex](prompts/codex-rtk.md)
- [Reescritura de comandos sin verificar](prompts/codex-sin-hook.md)
- [Transporte nativo no disponible](prompts/codex-sin-transporte.md)
- [Transporte nativo disponible](prompts/codex-transporte.md)

### Claude Code

- [Compilaciones y pruebas en Claude](prompts/claude-bash.md)
- [Edición directa en Claude](prompts/claude-directa.md)
- [Escritura sin Bash en Claude](prompts/claude-sin-bash.md)
- [Turno YOLO en Claude](prompts/claude-yolo.md)

### Antigravity

- [Compactación automática en Antigravity](prompts/antigravity-compactar.md)
- [Selección de miembros en Antigravity](prompts/antigravity-miembros.md)
- [Rutas del miembro de Antigravity](prompts/antigravity-rutas.md)
- [Restricciones de terminal en Antigravity](prompts/antigravity-sin-shell.md)

### OpenCode

- [Composición de las instrucciones de OpenCode](prompts/opencode-composicion.md)
- [Referencia de entrada en OpenCode](prompts/opencode-entrada.md)
- [Contexto reconstruido en OpenCode](prompts/opencode-historial.md)
- [Límites de las herramientas de OpenCode](prompts/opencode-limites.md)
- [Uso explícito de RTK en OpenCode](prompts/opencode-rtk.md)

### Ciclo de desarrollo con revisión

- [Autoridad del ciclo de desarrollo](prompts/ciclo-autoridad.md)
- [Cambio acotado en curso](prompts/ciclo-cambio.md)
- [Coordinación del ciclo de desarrollo](prompts/ciclo-lead.md)
- [Evaluación independiente del ciclo de desarrollo](prompts/ciclo-quality.md)
- [Revisión de una instantánea](prompts/ciclo-revision.md)
- [Verificación del ciclo de desarrollo](prompts/ciclo-verificacion.md)

### Otros modos de conversación e investigación

- [Edición revisada](prompts/edicion-revisada.md)
- [Coordinación de equipo v1](prompts/equipo-lead.md)
- [Evidencia del grafo preparado](prompts/grafo.md)
- [Encargo de investigación en Codex](prompts/investigacion-codex.md)
- [Encargo de investigación en OpenCode](prompts/investigacion-opencode.md)
- [Investigación v1](prompts/investigador.md)
- [Herramientas de investigación en Codex](prompts/investigador-codex.md)
- [Sesión ordinaria](prompts/ordinaria.md)
- [Conversación de solo lectura](prompts/solo-lectura.md)

## Skills

Los seis roles reciben los nombres y las descripciones de las 24 habilidades del [catálogo de sesión](../../crates/host/assets/session-skills.json). Cada rol decide qué manual necesita según la tarea. El [índice común](prompts/habilidades.md#índice-común-de-habilidades) muestra la lista completa y explica [qué ocurre si falla el índice](prompts/habilidades.md#si-falla-el-índice). [La búsqueda](herramientas/deck_skill_search.md) devuelve metadatos de hasta ocho coincidencias. [La carga](herramientas/deck_skill_load.md) entrega un archivo por solicitud. Que una habilidad aparezca en el catálogo no demuestra que se haya entregado o seguido.

El [instalador independiente](../../scripts/package-standalone-skills.py) distribuye las mismas 24 habilidades. Cada página identifica la clave de origen y su huella SHA-256.

| Identificador | Contenido | Recursos adicionales |
|---|---|---:|
| `api-and-interface-design` | [Diseño de API e interfaces](skills/api-and-interface-design.md) | 0 |
| `ci-cd-and-automation` | [Integración y entrega continuas](skills/ci-cd-and-automation.md) | 0 |
| `code-review-and-quality` | [Revisión y calidad del código](skills/code-review-and-quality.md) | 0 |
| `code-simplification` | [Simplificación del código](skills/code-simplification.md) | 0 |
| `cognitive-doc-design` | [Documentación centrada en el lector](skills/cognitive-doc-design.md) | 1 |
| `comment-writer` | [Comentarios de colaboración](skills/comment-writer.md) | 0 |
| `database-design-and-optimization` | [Diseño y optimización de bases de datos](skills/database-design-and-optimization.md) | 0 |
| `debugging-and-error-recovery` | [Depuración y recuperación de errores](skills/debugging-and-error-recovery.md) | 0 |
| `deck-verification` | [Verificación de cambios en Deck](skills/deck-verification.md) | 0 |
| `deprecation-and-migration` | [Retirada y migración de sistemas](skills/deprecation-and-migration.md) | 0 |
| `documentation-and-adrs` | [Documentación y decisiones de arquitectura](skills/documentation-and-adrs.md) | 0 |
| `doubt-driven-development` | [Evaluación de afirmaciones con contraejemplos](skills/doubt-driven-development.md) | 0 |
| `fixing-metadata` | [Corrección de metadatos](skills/fixing-metadata.md) | 0 |
| `git-workflow-and-versioning` | [Flujo de trabajo y versiones con Git](skills/git-workflow-and-versioning.md) | 0 |
| `idea-refine` | [Refinamiento de ideas](skills/idea-refine.md) | 3 |
| `interview-me` | [Entrevista para resolver una decisión](skills/interview-me.md) | 0 |
| `judgment-day` | [Revisión doble e independiente](skills/judgment-day.md) | 0 |
| `performance-optimization` | [Optimización del rendimiento](skills/performance-optimization.md) | 0 |
| `playwright-cli` | [Automatización con Playwright CLI](skills/playwright-cli.md) | 10 |
| `scalable-system-architecture` | [Arquitectura de sistemas escalables](skills/scalable-system-architecture.md) | 0 |
| `security-and-hardening` | [Seguridad y protección del sistema](skills/security-and-hardening.md) | 0 |
| `shipping-and-launch` | [Publicación y lanzamiento](skills/shipping-and-launch.md) | 0 |
| `using-agent-skills` | [Selección de habilidades del agente](skills/using-agent-skills.md) | 0 |
| `web-quality-audit` | [Auditoría de calidad web](skills/web-quality-audit.md) | 0 |

## Herramientas

Cuando Deck ofrece una herramienta, el modelo puede leer la descripción y el esquema de entrada. Las 34 páginas distinguen variantes con el mismo nombre. Los campos obligatorios, las anotaciones y la lista de miembros pueden variar según el contexto. [El catálogo de sesión](../../crates/host/src/session_mcp/inventory.rs#L84) aplica esas condiciones y [Antigravity](../../crates/host/src/agy.rs#L45) adapta los esquemas.

### Tareas y orientación

- [Delegar una tarea](herramientas/deck_delegate.md) · `deck_delegate`
- [Identificar las tareas y sus responsables](herramientas/deck_task_list.md) · `deck_task_list`
- [Orientar durante la ejecución](herramientas/deck_task_guide.md) · `deck_task_guide`
- [Consultar un informe como Lead](herramientas/deck_task_result.md) · `deck_task_result`
- [Consultar un informe como especialista](herramientas/miembro-deck_task_result.md) · `deck_task_result`
- [Registrar la revisión de Lead](herramientas/deck_task_integrate.md) · `deck_task_integrate`
- [Esperar tareas](herramientas/deck_task_wait.md) · `deck_task_wait`
- [Cancelar una tarea](herramientas/deck_task_cancel.md) · `deck_task_cancel`

### Decisiones y permisos

- [Solicitar permiso](herramientas/deck_approve.md) · `deck_approve`
- [Abrir una decisión](herramientas/deck_decision_open.md) · `deck_decision_open`
- [Consultar decisiones](herramientas/deck_decision_list.md) · `deck_decision_list`
- [Reformular una decisión](herramientas/deck_decision_revise.md) · `deck_decision_revise`
- [Resolver una decisión](herramientas/deck_decision_resolve.md) · `deck_decision_resolve`

### Contexto, archivos y vistas previas

- [Inspeccionar el árbol de trabajo](herramientas/deck_git_inspect.md) · `deck_git_inspect`
- [Publicar una vista previa](herramientas/deck_preview_expose.md) · `deck_preview_expose`
- [Enumerar vistas previas](herramientas/deck_preview_list.md) · `deck_preview_list`
- [Detener una vista previa](herramientas/deck_preview_stop.md) · `deck_preview_stop`
- [Consultar el historial](herramientas/deck_session_history.md) · `deck_session_history`
- [Compartir una captura](herramientas/deck_share_image.md) · `deck_share_image`
- [Cargar una skill o un recurso](herramientas/deck_skill_load.md) · `deck_skill_load`
- [Buscar skills](herramientas/deck_skill_search.md) · `deck_skill_search`

### Equipo con un investigador y ciclo de desarrollo

- [Gestionar un cambio acotado](herramientas/ciclo-deck_change.md) · `deck_change`
- [Delegar una investigación acotada](herramientas/equipo-deck_delegate.md) · `deck_delegate`
- [Pedir la interrupción de un intento](herramientas/equipo-deck_task_cancel.md) · `deck_task_cancel`
- [Continuar con el investigador](herramientas/equipo-deck_task_followup.md) · `deck_task_followup`
- [Recuperar el intento del investigador](herramientas/equipo-deck_task_result.md) · `deck_task_result`
- [Evaluar el informe del investigador](herramientas/equipo-deck_task_treat.md) · `deck_task_treat`

### Lectura y grafo acotados

- [Consultar la cobertura del índice](herramientas/grafo-graph_coverage.md) · `graph_coverage`
- [Buscar símbolos](herramientas/grafo-graph_search.md) · `graph_search`
- [Rastrear llamadas directas](herramientas/grafo-graph_trace.md) · `graph_trace`
- [Capturar un archivo de Rust](herramientas/investigacion-compact_read.md) · `compact_read`
- [Leer dentro del alcance](herramientas/investigacion-read.md) · `read`
- [Recuperar una captura](herramientas/investigacion-read_snapshot.md) · `read_snapshot`
- [Buscar texto literal](herramientas/investigacion-search.md) · `search`

## Alcance

Esta edición documenta el código de Deck con el catálogo de Configuración. Para auditar un caso concreto hay que conocer el modo, el rol, el runner, las capacidades habilitadas y si se reanudó la conversación. Se excluyen mensajes privados, credenciales, instrucciones privadas de proveedores y archivos personales de otros equipos. No se reconstruyó ninguna conversación real.

Los textos desplegables conservan los originales de los roles y de las skills. En las plantillas de ejecución se muestran los fragmentos que se combinan. Las herramientas muestran el esquema base en JSON. Las traducciones de skills se prepararon con modelos locales y correcciones puntuales. Para resolver dudas sobre un permiso, una negación o una cifra, compará la traducción con el original y el código enlazado.

Editar estas páginas solo cambia la documentación. Para cambiar lo que recibe el agente, usá el enlace de origen. El [empaquetador de skills](../../scripts/package-session-skills.py) genera el catálogo de sesión a partir de las habilidades visibles del [paquete independiente](../../scripts/package-standalone-skills.py). Las instrucciones de los roles se encuentran en [session-roles.json](../../crates/host/assets/session-roles.json).

[Licencia de roles](../../crates/host/assets/session-roles.LICENSE) · [Licencia de skills](../../crates/host/assets/session-skills.LICENSE)

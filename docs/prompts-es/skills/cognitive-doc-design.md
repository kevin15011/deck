# Documentación centrada en el lector

**Cuándo usar este contenido** — Ordenar una guía según las decisiones y tareas de quien la consulta.

[Índice de instrucciones](../README.md) · [Fuente](../../../crates/host/assets/session-skills.json) · [Licencia del paquete](../../../crates/host/assets/session-skills.LICENSE)

**Entrega bajo demanda.** La habilidad se carga por su identificador.

- Clave en el catálogo — `skills[name="cognitive-doc-design"].resources["SKILL.md"].text`
- SHA-256 — `54cbd12ca7f376d5ff8a3ad1c593014787f43d7574a275b5fe7d0bc1559f4fc1`

## Traducción al español

> Traducción asistida por modelos locales. Para comprobar una condición o copiar un literal, consulte el original al final de la página.

**Descripción** — Organice la documentación técnica en torno a la tarea del lector. Use esta habilidad al redactar o revisar una guía, un manual de operaciones, una RFC o un documento de referencia cuando el lector deba elegir una acción, reconocer un resultado o encontrar evidencia para decidir.

- `name` — `cognitive-doc-design`
- `license` — `Apache-2.0`
- `metadata` — `{"author": "gentleman-programming", "version": "1.0"}`



## Diseño de documentación cognitiva

Use `documentation-and-adrs` para decidir qué hechos, alternativas y motivos conviene dejar registrados para quienes mantengan el proyecto en el futuro. Use esta habilidad para decidir dónde colocar esa información para que el lector actual pueda aprovecharla correctamente.

### Defina a quién se dirige y elija un solo objetivo

Identifique quién abre la página, qué sabe y qué viene a hacer. «Un ingeniero de guardia que debe decidir si reanuda una cola» ofrece un criterio para evaluar cada párrafo. «Ingenieros» deja el criterio sin definir.

Aplique la distinción de Diátaxis a las páginas didácticas. Un **tutorial** guía al lector en su primera experiencia. Una **guía práctica** le permite completar una tarea conocida. Un **documento de referencia** le permite consultar un dato y las condiciones en que se aplica. Una **explicación** le ayuda a entender por qué algo funciona de determinada manera. Si un pasaje aborda un segundo objetivo, enlace a ese contenido donde surja la pregunta. Mantenga en la página todos los datos necesarios para la acción en curso.

### Abrir con lo que el lector necesita primero

Use el primer espacio adecuado que ofrezca la plantilla del proyecto.

| Documento | Qué presentar primero |
|---|---|
| RFC | Indique qué decisión sigue pendiente, qué recomienda y qué ventajas e inconvenientes podrían cambiar el sentido del voto. |
| Runbook | Nombre el síntoma, cómo saber si se aplica el procedimiento y la primera acción segura. |
| Guía de incorporación | Indique el primer resultado útil, qué necesita quien se incorpora para lograrlo y cómo sabrá que lo consiguió. |
| Pull request | Describa el comportamiento que se revisa, por dónde empezar la revisión y qué evidencia revelaría una regresión. |

### Ordene las ideas que el lector debe considerar en conjunto

- **Gestione la carga intrínseca.** Identifique los conceptos que el lector debe combinar para tomar la siguiente decisión. Si es principiante, preséntelos mediante un caso resuelto completo antes de introducir variantes. Mantenga cada condición junto a la acción que determina, aunque la sección se alargue.
- **Reduzca la carga cognitiva ajena a la tarea.** Retire del procedimiento los antecedentes, los avisos repetidos y las opciones que no se usan. Indique en cada advertencia la condición y su consecuencia. Integre los recordatorios habituales en el paso al que se aplican.
- **Facilite la formación de esquemas mentales.** Centre el aprendizaje en una relación que el lector pueda reutilizar. Explique por qué el caso resuelto produjo ese resultado. Luego cambie un dato de entrada y pida al lector que prediga el resultado.

### Mantenga la evidencia al lado de la acción

Evite dividir la atención. Coloque la salida esperada justo debajo del comando, anote el elemento del diagrama que está explicando e indique cada condición de parada inmediatamente antes del paso que podría impedir. Muestre el camino más corto hasta el primer resultado verificable. Deje para después las opciones adicionales del comando, los procedimientos alternativos y las explicaciones más detalladas.

**Antes** — «Envíe una notificación de prueba. Consulte más abajo la sección Estados de entrega». Varias secciones después, una tabla explica que `Queued` indica que la entrega está pendiente y `Delivered` que la notificación llegó al buzón de prueba.

**Después** — «Envíe una notificación de prueba. `Queued` indica que la entrega sigue pendiente. La configuración funciona cuando aparece `Delivered`, que confirma la recepción en el buzón de prueba».

Consulte los ejemplos de reescritura (`references/worked-rewrites.md`) para ver cómo una condición puede cambiar la acción siguiente o cómo las ventajas e inconvenientes de una opción pueden cambiar un voto.

### Compruebe la documentación con una tarea realista

Entregue al lector la página y una situación inicial realista. Determine de antemano qué respuesta se deduce del comportamiento documentado. Pídale que use la página sin darle pistas.

- En un procedimiento, si cambia una condición importante, ¿puede elegir el siguiente paso y señalar qué le permite continuar?
- En una propuesta, ¿puede decir qué queda por decidir e identificar qué evidencia cambiaría la recomendación?
- En un documento de referencia, ¿puede encontrar un valor junto con la condición en la que se aplica?
- En el material de aprendizaje, ¿puede reconocer el primer resultado satisfactorio y predecir qué ocurrirá en un caso similar?

Si el lector tiene que adivinar, localice el primer pasaje que dio pie a la respuesta equivocada. Traslade allí la indicación que falta o aclárela y repita el ejercicio. Si hace la revisión sin ayuda, siga los pasos de la misma tarea e indique dónde la página obliga a hacer una inferencia.


## Recursos que se cargan por separado

- `references/worked-rewrites.md` — Documento Markdown

## Original para cotejo

<details>
<summary>Comparar con el texto original íntegro</summary>

```text
---
name: cognitive-doc-design
description: Structure engineering docs around a reader's task. Use when drafting or reviewing a guide, runbook, RFC, or reference where readers must choose an action, recognize a result, or find evidence for a decision.
license: Apache-2.0
metadata:
  author: gentleman-programming
  version: "1.0"
---

# Cognitive Documentation Design

Use `documentation-and-adrs` to decide which facts, alternatives, and rationale future maintainers need on record. Use this skill to decide where those facts belong so the current reader can use them correctly.

## Choose the reader and one intent

Identify who opens the page, what they already know, and what they came to do. “An on-call engineer deciding whether to resume a queue” gives you a way to judge each paragraph. “Engineers” leaves that choice open.

Use the Diátaxis distinction for instructional pages. A **tutorial** guides a first experience. A **how-to** helps someone complete a known task. A **reference** lets them look up a fact and its conditions. An **explanation** helps them understand why something behaves as it does. When a passage switches to a second goal, link to it where that question arises. Keep any fact needed for the current action on the page.

## Open with what the reader needs first

Use the earliest suitable place in the project's template.

| Document | Opening move |
|---|---|
| RFC | State the open decision, your recommendation, and the tradeoff that could change the vote. |
| Runbook | Name the symptom, how to tell whether the procedure applies, and the first safe action. |
| Onboarding | Name the first useful result, what the newcomer needs to reach it, and how they will recognize success. |
| Pull request | Name the behavior under review, where to start inspecting it, and what evidence would reveal a regression. |

## Sequence the ideas the reader must hold together

- **Manage intrinsic load.** Find the concepts the reader must combine to make the next choice. For a newcomer, introduce them through one complete worked case before adding variations. Keep a branch with the action it governs, even when that makes the section longer.
- **Cut extraneous load.** Remove history, repeated notices, and unused options from the working path. Give each warning a condition and a consequence. Fold routine reminders into the step where they apply.
- **Support schema formation.** Direct learning effort toward a relationship the reader can reuse. Show why the worked case produced its result, then change one input and ask the learner to predict the outcome.

## Keep evidence beside the action

Avoid split attention. Put expected output directly under its command, annotate the diagram element being discussed, and put a stop condition immediately before the step it can block. Carry the shortest working path through its first verifiable result. Defer optional flags, alternate workflows, and deeper rationale until then.

**Before** — “Send a test notification. See Delivery states below.” Several sections later, a table defines `Queued` as awaiting delivery and `Delivered` as received by the test inbox.

**After** — “Send a test notification. `Queued` means it is still waiting. Setup succeeds when the status reads `Delivered`, confirming receipt by the test inbox.”

For a branch that changes the next action or a tradeoff that changes a vote, see [Worked rewrites](references/worked-rewrites.md).

## Verify with a reader task

Give the intended reader a realistic starting condition and the page. Decide in advance what answer the documented behavior supports. Ask the reader to use the page without coaching.

- For a procedure, can they choose the next action when a consequential condition changes and point to the signal that lets them continue?
- For a proposal, can they state what remains open and identify evidence that would change the recommendation?
- For reference material, can they retrieve a value together with the condition under which it applies?
- For learning material, can they recognize the first successful result and predict what happens in a nearby case?

When a reader guesses, point to the first passage that allowed the wrong answer. Move or clarify the missing cue there and retry that scenario. If reviewing alone, trace the same task and report where the page requires an inference.
```

</details>

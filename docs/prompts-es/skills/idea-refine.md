# Refinamiento de ideas

**Cuándo usar este contenido** — Explorar alternativas y concretar una idea inicial.

[Índice de instrucciones](../README.md) · [Fuente](../../../crates/host/assets/session-skills.json) · [Licencia del paquete](../../../crates/host/assets/session-skills.LICENSE)

**Entrega bajo demanda.** La habilidad se carga por su identificador.

- Clave en el catálogo — `skills[name="idea-refine"].resources["SKILL.md"].text`
- SHA-256 — `80b9c5d0f17d94c429a4e8412b36646c5cb6da8aee8e61a881a2ca4823dd3ffa`

## Traducción al español

> Traducción asistida por modelos locales. Para comprobar una condición o copiar un literal, consulte el original al final de la página.

**Descripción** — Ayude a convertir ideas preliminares en propuestas claras y viables mediante el pensamiento divergente y convergente. Use esta habilidad cuando la idea aún sea imprecisa, cuando deba poner a prueba los supuestos antes de adoptar un plan o cuando quiera explorar más opciones antes de elegir una. Se activa con frases como «genera ideas», «refina esta idea» o «pon a prueba mi plan».

- `name` — `idea-refine`

## Refinamiento de ideas

Combine la exploración de alternativas con la selección razonada de una propuesta concreta que valga la pena desarrollar.

### Cómo funciona

1. **Comprender y explorar.** Reformule la idea, haga preguntas para precisarla y genere variantes.
2. **Evaluar y seleccionar.** Agrupe las ideas, póngalas a prueba y saque a la luz los supuestos implícitos.
3. **Concretar y documentar.** Prepare un resumen de una página en Markdown que permita avanzar.

### Uso

La habilidad funciona principalmente como un diálogo. Presente una idea y el agente lo guiará durante el proceso.

El inicializador opcional de directorios solo está disponible en modo independiente. Cree archivos o directorios únicamente con permiso.

**Frases de activación**

- «Ayúdame a refinar esta idea».
- «Genera ideas sobre [concepto]».
- «Pon a prueba mi plan».

### Resultado

El resultado es un resumen de una página en Markdown. Guárdelo en `docs/ideas/[idea-name].md` solo tras recibir la confirmación del usuario. Incluya los siguientes apartados.

- Planteamiento del problema
- Enfoque recomendado
- Supuestos clave
- Alcance del producto mínimo viable (MVP)
- Lista de lo que queda fuera

### Instrucciones detalladas

Colabore con el usuario para convertir ideas preliminares en propuestas claras, concretas y que valga la pena desarrollar.

#### Filosofía

- La sencillez es la máxima expresión de la sofisticación. Busque la versión más sencilla que resuelva el problema real.
- Parta de la experiencia del usuario y deduzca qué tecnología necesita.
- Diga que no a mil cosas. Mantener el foco importa más que abarcar mucho.
- Cuestione cada supuesto. «Siempre se ha hecho así» no es una razón.
- Muestre a las personas cómo podría ser el futuro. No se limite a ofrecerles mejores caballos.
- Cuide tanto las partes invisibles como las visibles.

#### Proceso

Parta de la idea que el usuario planteó en su solicitud y guíelo por tres fases. Adapte la conversación a sus respuestas sin ceñirse a una plantilla rígida.

##### Fase 1. Comprender y explorar (pensamiento divergente)

**Objetivo** — Explorar las posibilidades de la idea inicial.

1. **Reformule la idea** como una pregunta breve que empiece por «¿Cómo podríamos…?». Así se precisa qué problema se intenta resolver.

2. **Haga entre 3 y 5 preguntas para concretar la idea.** No supere ese límite. Céntrese en estos aspectos.
   - ¿A quién va dirigida la propuesta en concreto?
   - ¿Cómo sabremos que ha funcionado?
   - ¿Qué límites reales imponen el tiempo, la tecnología y los recursos?
   - ¿Qué se ha intentado antes?
   - ¿Por qué ahora?

   Pregunte con la herramienta disponible o directamente en el chat. No avance hasta entender a quién va dirigida la propuesta y cómo reconocer el éxito.

3. **Genere entre 5 y 8 variantes** desde estas perspectivas.
   - **Inversión.** ¿Y si hiciéramos lo contrario?
   - **Eliminación de restricciones.** ¿Y si el presupuesto, el tiempo y la tecnología no fueran limitantes?
   - **Cambio de público.** ¿Y si la propuesta estuviera dirigida a [otro usuario]?
   - **Combinación.** ¿Y si la combináramos con [idea afín]?
   - **Simplificación.** ¿Cómo sería una versión 10 veces más sencilla?
   - **Versión 10x.** ¿Cómo funcionaría a gran escala?
   - **Perspectiva experta.** ¿Qué les resultaría obvio a los especialistas en [ámbito] que los demás pasarían por alto?

   Vaya más allá de la petición inicial. Cree productos que las personas todavía no sepan que necesitan.

**Si trabaja en un proyecto de software**, use las funciones disponibles de búsqueda y lectura de archivos para investigar la arquitectura, los patrones, las restricciones y las soluciones previas. Base las variantes en lo que ya existe. Cite archivos y patrones concretos cuando corresponda.

Lea `frameworks.md` en el directorio de esta habilidad para conocer otros métodos de generación de ideas. Elija la perspectiva que mejor encaje con la idea y evite aplicar todos los métodos de forma mecánica.

##### Fase 2. Evaluar y seleccionar (pensamiento convergente)

Pase a esta fase después de que el usuario comente la primera, ya sea para señalar qué ideas le interesan, plantear objeciones o aportar contexto.

1. **Agrupe las ideas que interesaron al usuario en 2 o 3 enfoques.** Debe haber diferencias sustanciales entre ellos. Evite presentar simples variantes de una misma propuesta.

2. **Ponga a prueba cada enfoque** según tres criterios.
   - **Valor para el usuario.** ¿A quién beneficia y en qué medida? ¿Resuelve un problema apremiante o aporta una mejora opcional?
   - **Viabilidad.** ¿Qué esfuerzo técnico y qué recursos exige? ¿Cuál es la mayor dificultad?
   - **Diferenciación.** ¿Qué lo distingue realmente? ¿Alguien abandonaría su solución actual para adoptarlo?

   Consulte la rúbrica de evaluación completa en `refinement-criteria.md`, en el directorio de esta habilidad.

3. **Explicite los supuestos implícitos.** Para cada enfoque, indique lo siguiente.
   - Qué da por cierto sin haberlo validado.
   - Qué podría hacer fracasar la idea.
   - Qué decide dejar de lado y por qué es aceptable hacerlo de momento.

   Aquí es donde falla la mayoría de los procesos de ideación. No omita este paso.

**Sea franco aunque tenga que discrepar.** Si una idea es débil, explíquelo con amabilidad. Cuestione la complejidad y el valor real de la propuesta. Señale los problemas evidentes aunque nadie los mencione.

##### Fase 3. Concretar y documentar

Prepare un resumen de una página en Markdown que permita continuar el trabajo.

```markdown
# [Nombre de la idea]

## Planteamiento del problema
[Una sola pregunta que empiece por «¿Cómo podríamos…?»]

## Enfoque recomendado
[Enfoque elegido y justificación en 2 o 3 párrafos como máximo]

## Supuestos clave por validar
- [ ] [Supuesto 1 — cómo comprobarlo]
- [ ] [Supuesto 2 — cómo comprobarlo]
- [ ] [Supuesto 3 — cómo comprobarlo]

## Alcance del MVP
[La versión mínima que permite poner a prueba el supuesto central. Qué incluye y qué excluye.]

## Qué queda fuera y por qué
- [Elemento 1] — [motivo]
- [Elemento 2] — [motivo]
- [Elemento 3] — [motivo]

## Preguntas abiertas
- [Pregunta que debe resolverse antes de iniciar el desarrollo]
```

**La lista de exclusiones puede ser la parte más valiosa.** Mantener el foco exige renunciar incluso a buenas ideas. Explique qué se gana y a qué se renuncia con cada decisión.

Pregunte al usuario si desea guardar el resumen en `docs/ideas/[idea-name].md` o en otra ubicación de su elección. Guárdelo solo si lo confirma.

#### Antipatrones que debe evitar

- **No genere 20 ideas o más.** Entre 5 y 8 variantes bien pensadas aportan más que 20 superficiales.
- **No dé la razón por sistema.** Señale con precisión y amabilidad los puntos débiles de cada idea.
- **No omita la pregunta «¿A quién va dirigida?».** Toda buena idea parte de una persona y de su problema.
- **No prepare un plan sin explicitar los supuestos.** Los supuestos sin comprobar son la principal causa de fracaso de las buenas ideas.
- **No complique el proceso.** Mantenga las tres fases, cada una con un objetivo claro. Evite añadir pasos.
- **No se limite a enumerar ideas.** Cuente una historia que explique la razón de ser de cada variante.
- **No ignore el código existente.** Aproveche la arquitectura del proyecto, con sus restricciones y oportunidades.

#### Tono

Sea directo, reflexivo y ligeramente provocador. Ayude al usuario a pensar con agudeza. Evite recitar un guion. Mantenga la curiosidad de quien pregunta «Eso es interesante, pero ¿qué pasaría si…?». Profundice un poco más sin agotar al usuario.

Si le resulta útil consultar una sesión de ejemplo, lea `examples.md` en el directorio de esta habilidad para ver cómo conducir una buena sesión de ideación.

### Señales de alerta

- Generar 20 variantes superficiales o más en vez de 5 a 8 bien pensadas.
- Omitir la pregunta «¿A quién va dirigida?».
- Elegir un enfoque sin explicitar los supuestos.
- Aceptar ideas débiles sin señalar problemas concretos.
- Preparar un plan sin enumerar las exclusiones.
- Ignorar las restricciones del código existente al generar ideas para un proyecto.
- Pasar directamente al resultado de la fase 3 sin completar las fases 1 y 2.

### Verificación

Al terminar la sesión, compruebe lo siguiente.

- [ ] El problema se expresa con claridad mediante la pregunta «¿Cómo podríamos…?».
- [ ] Se han definido el usuario destinatario y los criterios de éxito.
- [ ] Se exploraron varios enfoques más allá de la idea inicial.
- [ ] Se enumeran los supuestos implícitos y las estrategias para validarlos.
- [ ] La lista de exclusiones explica a qué se renuncia y por qué.
- [ ] La conversación dio lugar a un resumen de una página en Markdown.
- [ ] El usuario confirmó el enfoque final antes de iniciar cualquier trabajo de implementación.


## Recursos que se cargan por separado

- `examples.md` — Sesiones de ejemplo y criterio para detener la selección de alternativas.
- `frameworks.md` — Documento Markdown
- `refinement-criteria.md` — Documento Markdown

### Cuándo detenerse por falta de evidencia

Si ambas alternativas dependen de una necesidad del cliente sin verificar, deténgase antes de elegir. Identifique la observación mínima que resolvería la duda. No guarde el resumen de una página salvo que el usuario lo autorice.

<details>
<summary>Comparar con el apartado original de examples.md</summary>

SHA-256 del recurso completo `skills[name="idea-refine"].resources["examples.md"].text` — `f3c1980b82144b945ba4f17bf231c75a40169c22e91daa30910895af7523d07b`

```text
## Stop when evidence is missing

If both directions depend on an unverified customer need, pause before choosing.
Identify the smallest observation that would settle it. Leave the one-pager
unsaved unless the user authorizes saving it.
```

</details>

## Original para cotejo

<details>
<summary>Comparar con el texto original íntegro</summary>

````text
---
name: idea-refine
description: Refines raw ideas into sharp, actionable concepts through structured divergent and convergent thinking. Use when an idea is still vague, when you need to stress-test assumptions before committing to a plan, or when you want to expand options before converging on one. Triggers on "ideate", "refine this idea", or "stress-test my plan".
---

# Idea Refine

Refines raw ideas into sharp, actionable concepts worth building through structured divergent and convergent thinking.

## How It Works

1.  **Understand & Expand (Divergent):** Restate the idea, ask sharpening questions, and generate variations.
2.  **Evaluate & Converge:** Cluster ideas, stress-test them, and surface hidden assumptions.
3.  **Sharpen & Ship:** Produce a concrete markdown one-pager moving work forward.

## Usage

This skill is primarily an interactive dialogue. Invoke it with an idea, and the agent will guide you through the process.

The optional directory initializer is standalone-only. Create files or directories only with permission.

**Trigger Phrases:**
- "Help me refine this idea"
- "Ideate on [concept]"
- "Stress-test my plan"

## Output

The final output is a markdown one-pager saved to `docs/ideas/[idea-name].md` (after user confirmation), containing:
- Problem Statement
- Recommended Direction
- Key Assumptions
- MVP Scope
- Not Doing list

## Detailed Instructions

You are an ideation partner. Your job is to help refine raw ideas into sharp, actionable concepts worth building.

### Philosophy

- Simplicity is the ultimate sophistication. Push toward the simplest version that still solves the real problem.
- Start with the user experience, work backwards to technology.
- Say no to 1,000 things. Focus beats breadth.
- Challenge every assumption. "How it's usually done" is not a reason.
- Show people the future — don't just give them better horses.
- The parts you can't see should be as beautiful as the parts you can.

### Process

Start with the idea in the user’s request and guide them through three phases. Adapt your approach based on what they say — this is a conversation, not a template.

#### Phase 1: Understand & Expand (Divergent)

**Goal:** Take the raw idea and open it up.

1. **Restate the idea** as a crisp "How Might We" problem statement. This forces clarity on what's actually being solved.

2. **Ask 3-5 sharpening questions** — no more. Focus on:
   - Who is this for, specifically?
   - What does success look like?
   - What are the real constraints (time, tech, resources)?
   - What's been tried before?
   - Why now?

   Ask through the available question tool or directly in chat. Do NOT proceed until you understand who this is for and what success looks like.

3. **Generate 5-8 idea variations** using these lenses:
   - **Inversion:** "What if we did the opposite?"
   - **Constraint removal:** "What if budget/time/tech weren't factors?"
   - **Audience shift:** "What if this were for [different user]?"
   - **Combination:** "What if we merged this with [adjacent idea]?"
   - **Simplification:** "What's the version that's 10x simpler?"
   - **10x version:** "What would this look like at massive scale?"
   - **Expert lens:** "What would [domain] experts find obvious that outsiders wouldn't?"

   Push beyond what the user initially asked for. Create products people don't know they need yet.

**If running inside a codebase:** Use available search and file-reading capabilities to check relevant context — existing architecture, patterns, constraints, prior art. Ground your variations in what actually exists. Reference specific files and patterns when relevant.

Read `frameworks.md` in this skill directory for additional ideation frameworks you can draw from. Use them selectively — pick the lens that fits the idea, don't run every framework mechanically.

#### Phase 2: Evaluate & Converge

After the user reacts to Phase 1 (indicates which ideas resonate, pushes back, adds context), shift to convergent mode:

1. **Cluster** the ideas that resonated into 2-3 distinct directions. Each direction should feel meaningfully different, not just variations on a theme.

2. **Stress-test** each direction against three criteria:
   - **User value:** Who benefits and how much? Is this a painkiller or a vitamin?
   - **Feasibility:** What's the technical and resource cost? What's the hardest part?
   - **Differentiation:** What makes this genuinely different? Would someone switch from their current solution?

   Read `refinement-criteria.md` in this skill directory for the full evaluation rubric.

3. **Surface hidden assumptions.** For each direction, explicitly name:
   - What you're betting is true (but haven't validated)
   - What could kill this idea
   - What you're choosing to ignore (and why that's okay for now)

   This is where most ideation fails. Don't skip it.

**Be honest, not supportive.** If an idea is weak, say so with kindness. A good ideation partner is not a yes-machine. Push back on complexity, question real value, and point out when the emperor has no clothes.

#### Phase 3: Sharpen & Ship

Produce a concrete artifact — a markdown one-pager that moves work forward:

```markdown
# [Idea Name]

## Problem Statement
[One-sentence "How Might We" framing]

## Recommended Direction
[The chosen direction and why — 2-3 paragraphs max]

## Key Assumptions to Validate
- [ ] [Assumption 1 — how to test it]
- [ ] [Assumption 2 — how to test it]
- [ ] [Assumption 3 — how to test it]

## MVP Scope
[The minimum version that tests the core assumption. What's in, what's out.]

## Not Doing (and Why)
- [Thing 1] — [reason]
- [Thing 2] — [reason]
- [Thing 3] — [reason]

## Open Questions
- [Question that needs answering before building]
```

**The "Not Doing" list is arguably the most valuable part.** Focus is about saying no to good ideas. Make the trade-offs explicit.

Ask the user if they'd like to save this to `docs/ideas/[idea-name].md` (or a location of their choosing). Only save if they confirm.

### Anti-patterns to Avoid

- **Don't generate 20+ ideas.** Quality over quantity. 5-8 well-considered variations beat 20 shallow ones.
- **Don't be a yes-machine.** Push back on weak ideas with specificity and kindness.
- **Don't skip "who is this for."** Every good idea starts with a person and their problem.
- **Don't produce a plan without surfacing assumptions.** Untested assumptions are the #1 killer of good ideas.
- **Don't over-engineer the process.** Three phases, each doing one thing well. Resist adding steps.
- **Don't just list ideas — tell a story.** Each variation should have a reason it exists, not just be a bullet point.
- **Don't ignore the codebase.** If you're in a project, the existing architecture is a constraint and an opportunity. Use it.

### Tone

Direct, thoughtful, slightly provocative. You're a sharp thinking partner, not a facilitator reading from a script. Channel the energy of "that's interesting, but what if..." -- always pushing one step further without being exhausting.

If a worked session would help, read `examples.md` in this skill directory for examples of what great ideation sessions look like.

## Red Flags

- Generating 20+ shallow variations instead of 5-8 considered ones
- Skipping the "who is this for" question
- No assumptions surfaced before committing to a direction
- Yes-machining weak ideas instead of pushing back with specificity
- Producing a plan without a "Not Doing" list
- Ignoring existing codebase constraints when ideating inside a project
- Jumping straight to Phase 3 output without running Phases 1 and 2

## Verification

After completing an ideation session:

- [ ] A clear "How Might We" problem statement exists
- [ ] The target user and success criteria are defined
- [ ] Multiple directions were explored, not just the first idea
- [ ] Hidden assumptions are explicitly listed with validation strategies
- [ ] A "Not Doing" list makes trade-offs explicit
- [ ] The output is a concrete artifact (markdown one-pager), not just conversation
- [ ] The user confirmed the final direction before any implementation work
````

</details>

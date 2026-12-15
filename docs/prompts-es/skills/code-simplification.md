# Simplificación del código

**Cuándo usar este contenido** — Mejorar la claridad del código sin alterar su comportamiento.

[Índice de instrucciones](../README.md) · [Fuente](../../../crates/host/assets/session-skills.json) · [Licencia del paquete](../../../crates/host/assets/session-skills.LICENSE)

**Entrega bajo demanda.** La habilidad se carga por su identificador.

- Clave en el catálogo — `skills[name="code-simplification"].resources["SKILL.md"].text`
- SHA-256 — `780998a7718269b655b4d1bdd24ba7349ddeabd2eb4c6693483f3fb47938fb8c`

## Traducción al español

> Traducción asistida por modelos locales. Para comprobar una condición o copiar un literal, consulte el original al final de la página.

**Descripción** — Simplifica el código para mayor claridad. Use cuando refactorice código para mayor claridad sin cambiar el comportamiento. Use cuando el código funciona pero es más difícil de leer, mantener o extender de lo que debería ser. Use cuando revise código que ha acumulado complejidad innecesaria.

- `name` — `code-simplification`



## Simplificación de código

> Inspirado en el [Claude Code Simplifier plugin](https://github.com/anthropics/claude-plugins-official/blob/main/plugins/code-simplifier/agents/code-simplifier.md). Adaptado aquí como una habilidad agnóstica de modelo y dirigida por procesos para cualquier agente de codificación de IA.

### Sinopsis

Simplifica el código reduciendo la complejidad mientras preservas el comportamiento exacto. El objetivo no es menos líneas — Es un código que es más fácil de leer, entender, modificar y depurar. Cada simplificación debe pasar una prueba simple: "¿Un nuevo miembro del equipo entendería esto más rápido que el original?"

### Cuándo usar

- Después de que una característica está funcionando y las pruebas pasan, pero la implementación se siente más pesada de lo que necesita ser
- Durante la revisión del código cuando se marcan problemas de legibilidad o complejidad
- Cuando encuentras lógica profundamente anidada, funciones largas o nombres poco claros
- Cuando se refactoriza código escrito bajo presión de tiempo
- Al consolidar la lógica relacionada dispersa en los archivos
- Después de fusionar cambios que introdujeron duplicación o inconsistencia

**Cuando no se debe usar:**

- El código ya está limpio y legible — No simplifiques por el bien de la misma
- No entiendes lo que el código hace todavía — comprender antes de simplificar
- El código es crítico para el rendimiento y la versión "más simple" sería considerablemente más lenta.
- Estás a punto de reescribir el módulo por completo — Simplificar el esfuerzo de los desperdicios de código desechable

### Los cinco principios

#### 1. Conservar el comportamiento exactamente

No cambies lo que hace el código — sólo cómo lo expresa. Todas las entradas, salidas, efectos secundarios, comportamiento de error y casos de borde deben permanecer idénticos. Si no estás seguro de que una simplificación preserve el comportamiento, no lo hagas.

```
PREGUNTAS ANTES DE CADA CAMBIO:
→ ¿Produce esto la misma salida para cada entrada?
→ ¿Mantiene el mismo comportamiento de error?
→ ¿Esto mantiene los mismos efectos secundarios y ordenar?
→ ¿Coincide el comportamiento observable con la referencia previa al cambio, incluidos los errores y el orden de los efectos?
```

#### 2. Siga las convenciones del proyecto

Simplificar significa hacer que el código sea más consistente con la base de código, no imponer preferencias externas. Antes de simplificar:

```
1. Leer CLAUDE.md / convenciones de proyectos
2. Estudia cómo el código vecino maneja patrones similares
3. Combina el estilo del proyecto para:
   - Importación de pedidos y sistema de módulos
   - Estilo de declaración de función
   - Convenciones de nomenclatura
   - Patrones de manejo de errores
   - Profundidad de anotación de tipo
```

La simplificación que rompe la coherencia del proyecto no es simplificación — Es churn.

#### 3. Prefiero la claridad sobre la inteligencia

El código explícito es mejor que el código compacto cuando la versión compacta requiere una pausa mental para analizar.

```typescript
// UNCLEAR: Dense ternary chain
const label = isNew ? 'New' : isUpdated ? 'Updated' : isArchived ? 'Archived' : 'Active';

// CLEAR: Readable mapping
function getStatusLabel(item: Item): string {
  if (item.isNew) return 'New';
  if (item.isUpdated) return 'Updated';
  if (item.isArchived) return 'Archived';
  return 'Active';
}
```

```typescript
// UNCLEAR: Chained reduces with inline logic
const result = items.reduce((acc, item) => ({
  ...acc,
  [item.id]: { ...acc[item.id], count: (acc[item.id]?.count ?? 0) + 1 }
}), {});

// CLEAR: Named intermediate step
const countById = new Map<string, number>();
for (const item of items) {
  countById.set(item.id, (countById.get(item.id) ?? 0) + 1);
}
```

#### 4. Mantener el equilibrio

La simplificación tiene un modo de fallo: sobre simplificación. Atentos a estas trampas:

- **Inline demasiado agresiva** — Quitar un ayudante que le dio un nombre a un concepto hace que el sitio de llamadas sea más difícil de leer
- **Combinar lógica no relacionada** — dos funciones simples combinadas en una función compleja no es más simple
- **Eliminar la abstracción "innecesaria"** — existen algunas abstracciones para la extensibilidad o la testeabilidad, no la complejidad
- **Optimización para el recuento de líneas** — menos líneas no es el objetivo; la comprensión más fácil es

#### 5. Alcance de lo que cambió

Por defecto para simplificar el código recientemente modificado. Evite los refactores de código no relacionado a menos que se le pida explícitamente que amplíe el alcance. La simplificación no scoped crea ruido en las diferencias y corre el riesgo de regresiones no deseadas.

### El proceso de simplificación

#### Paso 1: Entender antes de tocar (valla de Chesterton)

Antes de cambiar o eliminar algo, entienda por qué existe. Este es el Valla de Chesterton: si ves una valla al otro lado de una calle y no entiendes por qué está ahí, no la derribes. Primero entienda la razón, luego decida si la razón sigue siendo válida.

```
ANTES DE SIMPLIFICAR, RESPUESTA:
- ¿Cuál es la responsabilidad de este código?
- ¿Cómo lo llama? ¿Cómo se llama?
- ¿Cuáles son los casos de borde y las rutas de error?
- ¿Existen pruebas que definan el comportamiento esperado?
- ¿Por qué podría haber sido escrito de esta manera? (Rendimiento? ¿Constricción de plataforma? ¿Razón histórica?).
- Check git culp: ¿cuál fue el contexto original de este código?
```

Si no puedes responder a estas preguntas, no estás listo para simplificar. Lea más contexto primero.

#### Paso 2: Identificar oportunidades de simplificación

Escanee para estos patrones — cada uno es una señal concreta, no un vago olor:

**Complejidad estructural:**

| Patrón | Señal | Simplificación |
|---------|--------|----------------|
| Anidación profunda (3 + niveles) | Difícil de seguir el flujo de control | Extraer condiciones en cláusulas de protección o funciones auxiliares |
| Funciones largas (50 + líneas) | Múltiples responsabilidades | Dividir en funciones enfocadas con nombres descriptivos |
| ternarios anidados | Requiere pila mental para analizar | Reemplazar con cadenas if/else, interruptores u objetos de búsqueda |
| Banderas de parámetros booleanos | `doThing(true, false, true)` | Reemplazar con objetos de opciones o funciones separadas |
| Condicionales repetidos | Mismo check `if` en varios lugares | Extraer a una función predicado bien llamada |

**Nombramiento y legibilidad:**

| Patrón | Señal | Simplificación |
|---------|--------|----------------|
| Nombres genéricos | `data`, `result`, `temp`, `val`, `item` | Cambiar el nombre para describir el contenido: `userProfile`, `validationErrors` |
| Nombres abreviados | `usr`, `cfg`, `btn`, `evt` | Usar palabras completas a menos que la abreviatura sea universal ( `id`, `url`, `api`) |
| Nombres engañosos | Función llamada `get` que también muta estado | Renombrar para reflejar el comportamiento real |
| Comentarios que explican "qué" | `// increment counter` por encima de `count++` | Eliminar el comentario — El código es lo suficientemente claro |
| Comentarios que explican "por qué" | `// Retry because the API is flaky under load` | Mantenga estos — tienen intención que el código no puede expresar |

**Redundancia:**

| Patrón | Señal | Simplificación |
|---------|--------|----------------|
| Lógica duplicada | Mismo 5 + líneas en múltiples lugares | Extraer a una función compartida |
| Código muerto | Ramas inaccesibles, variables no utilizadas, bloques comentados | Eliminar (después de confirmar que está realmente muerto) |
| Abstracciones innecesarias | Envoltorio que no añade valor | En línea con el envoltorio, llame directamente a la función subyacente |
| Patrones sobrediseñados | Factory-for-a-factory, strategy-with-one-strategy | Sustitúyase por el enfoque directo simple |
| Aserciones de tipo redundante | Casting a un tipo que ya se infiere | Eliminar la afirmación |

#### Paso 3 : Aplicar cambios de forma incremental

Haz una simplificación a la vez. Ejecutar pruebas enfocadas después de cada paso y las comprobaciones afectadas una vez al final. **Envíe los cambios de refactorización por separado de los cambios de corrección de errores o características.** Una PR que refactoriza y agrega una característica es dos PR — Los dividimos.

```
PARA UNA SIMPLIFICACIÓN:
1. Haz el cambio
2. Ejecute las comprobaciones enfocadas para este paso
3. Compare con la referencia inicial antes de continuar
4. Si algo falla, examine el diff y aísle la causa
```

Evite agrupar múltiples simplificaciones en un solo cambio no probado. Si algo se rompe, necesitas saber qué simplificación lo causó.

**La regla de 500:** Si una refactorización tocara más de 500 líneas, invierta en automatización (mods de código, sed scripts, AST transforma) en lugar de hacer los cambios a mano. Las ediciones manuales a esa escala son propensas a errores y agotadoras de revisar.

#### Paso 4 : Verificar el resultado

Después de todas las simplificaciones, retroceda y evalúe el conjunto:

```
COMPARAR ANTES Y DESPUÉS:
- ¿Es la versión simplificada realmente más fácil de entender?
- ¿Introdujo nuevos patrones inconsistentes con la base de código?
- ¿Es el diff limpio y revisable?
- ¿Aprobaría un compañero de equipo este cambio?
```

Si se pierde claridad, revise únicamente sus propias modificaciones. Conserve el trabajo ajeno al cambio. Antes de cualquier operación destructiva de Git, advierta de la pérdida irreversible y espere una confirmación informada en un mensaje aparte que repita el comando exacto.

### Orientación específica del idioma

#### TypeScript / JavaScript

```typescript
// SIMPLIFY: Unnecessary async wrapper
// Before
async function getUser(id: string): Promise<User> {
  return await userService.findById(id);
}
// After
function getUser(id: string): Promise<User> {
  return userService.findById(id);
}

// SIMPLIFY: Verbose conditional assignment
// Before
let displayName: string;
if (user.nickname) {
  displayName = user.nickname;
} else {
  displayName = user.fullName;
}
// After
const displayName = user.nickname || user.fullName;

// SIMPLIFY: Manual array building
// Before
const activeUsers: User[] = [];
for (const user of users) {
  if (user.isActive) {
    activeUsers.push(user);
  }
}
// After
const activeUsers = users.filter((user) => user.isActive);

// SIMPLIFY: Redundant boolean return
// Before
function isValid(input: string): boolean {
  if (input.length > 0 && input.length < 100) {
    return true;
  }
  return false;
}
// After
function isValid(input: string): boolean {
  return input.length > 0 && input.length < 100;
}
```

#### Python

```python
# SIMPLIFY: Verbose dictionary building
# Before
result = {}
for item in items:
    result[item.id] = item.name
# After
result = {item.id: item.name for item in items}

# SIMPLIFY: Nested conditionals with early return
# Before
def process(data):
    if data is not None:
        if data.is_valid():
            if data.has_permission():
                return do_work(data)
            else:
                raise PermissionError("No permission")
        else:
            raise ValueError("Invalid data")
    else:
        raise TypeError("Data is None")
# After
def process(data):
    if data is None:
        raise TypeError("Data is None")
    if not data.is_valid():
        raise ValueError("Invalid data")
    if not data.has_permission():
        raise PermissionError("No permission")
    return do_work(data)
```

#### React / JSX

```tsx
// SIMPLIFY: Verbose conditional rendering
// Before
function UserBadge({ user }: Props) {
  if (user.isAdmin) {
    return <Badge variant="admin">Admin</Badge>;
  } else {
    return <Badge variant="default">User</Badge>;
  }
}
// After
function UserBadge({ user }: Props) {
  const variant = user.isAdmin ? 'admin' : 'default';
  const label = user.isAdmin ? 'Admin' : 'User';
  return <Badge variant={variant}>{label}</Badge>;
}

// SIMPLIFY: Prop drilling through intermediate components
// Before — consider whether context or composition solves this better.
// This is a judgment call — flag it, don't auto-refactor.
```

### Justificaciones habituales

| Racionalización | Realidad |
|---|---|
| "Está funcionando, no hay necesidad de tocarlo" | El código de trabajo que es difícil de leer será difícil de arreglar cuando se rompa. Simplificar ahora ahorra tiempo en cada cambio futuro. |
| "Menos líneas es siempre más simple" | Un ternario anidado de línea 1 no es más simple que una línea 5 if/else. La simplicidad se trata de la velocidad de comprensión, no del conteo de líneas. |
| "Voy a simplificar rápidamente este código no relacionado también" | La simplificación descomada crea diferencias ruidosas y riesgos de regresiones en el código que no tenía intención de cambiar. Manténgase enfocado. |
| "Los tipos lo hacen autodocumentar" | Estructura de documentos, no intención. Una función bien llamada explica *why* mejor que una firma tipo explica *what*. |
| "Esta abstracción podría ser útil más tarde" | No conserves abstracciones especulativas. Si no se usa ahora, es complejidad sin valor. Retire y vuelva a agregar cuando sea necesario. |
| "El autor original debe haber tenido una razón" | Tal vez. Check git culpa — Aplica la cerca de Chesterton. Pero la complejidad acumulada a menudo no tiene razón; es solo el residuo de la iteración bajo presión. |
| "Voy a refactorizar al añadir esta función" | Separar el refactoring del trabajo de características. Los cambios mixtos son más difíciles de revisar, revertir y entender en la historia. |

### Señales de alerta

- Simplificación que requiere modificar las pruebas para pasar (es probable que haya cambiado el comportamiento)
- Código "simplificado" que es más largo y difícil de seguir que el original
- Cambiar el nombre de las cosas para que coincidan con sus preferencias en lugar de las convenciones del proyecto
- Eliminar el manejo de errores porque "hace que el código sea más limpio"
- Simplificando el código que no entiendes completamente
- Combinando muchas simplificaciones en un commit grande y difícil de revisar
- Refactorizar código fuera del alcance de la tarea actual sin que se le pida

### Verificación

Después de completar un pase de simplificación:

- [ ] Las comprobaciones afectadas pasan y el comportamiento coincide con una referencia fiable establecida antes de editar
- [ ] Construir con éxito sin nuevas advertencias
- [ ] Linter/formatter pases (sin regresiones de estilo)
- [ ] Cada simplificación es un cambio revisable e incremental.
- [ ] La diferencia está limpia — No hay cambios no relacionados mezclados en
- [ ] El código simplificado sigue las convenciones del proyecto (comprobado contra CLAUDE.md o equivalente)
- [ ] No se eliminó ni se debilitó ningún manejo de errores
- [ ] No quedó ningún código muerto (importaciones no utilizadas, ramas inalcanzables)
- [ ] Un compañero de equipo o agente de revisión aprobaría el cambio como una mejora neta.

## Original para cotejo

<details>
<summary>Comparar con el texto original íntegro</summary>

````text
---
name: code-simplification
description: Simplifies code for clarity. Use when refactoring code for clarity without changing behavior. Use when code works but is harder to read, maintain, or extend than it should be. Use when reviewing code that has accumulated unnecessary complexity.
---

# Code Simplification

> Inspired by the [Claude Code Simplifier plugin](https://github.com/anthropics/claude-plugins-official/blob/main/plugins/code-simplifier/agents/code-simplifier.md). Adapted here as a model-agnostic, process-driven skill for any AI coding agent.

## Overview

Simplify code by reducing complexity while preserving exact behavior. The goal is not fewer lines — it's code that is easier to read, understand, modify, and debug. Every simplification must pass a simple test: "Would a new team member understand this faster than the original?"

## When to Use

- After a feature is working and tests pass, but the implementation feels heavier than it needs to be
- During code review when readability or complexity issues are flagged
- When you encounter deeply nested logic, long functions, or unclear names
- When refactoring code written under time pressure
- When consolidating related logic scattered across files
- After merging changes that introduced duplication or inconsistency

**When NOT to use:**

- Code is already clean and readable — don't simplify for the sake of it
- You don't understand what the code does yet — comprehend before you simplify
- The code is performance-critical and the "simpler" version would be measurably slower
- You're about to rewrite the module entirely — simplifying throwaway code wastes effort

## The Five Principles

### 1. Preserve Behavior Exactly

Don't change what the code does — only how it expresses it. All inputs, outputs, side effects, error behavior, and edge cases must remain identical. If you're not sure a simplification preserves behavior, don't make it.

```
ASK BEFORE EVERY CHANGE:
→ Does this produce the same output for every input?
→ Does this maintain the same error behavior?
→ Does this preserve the same side effects and ordering?
→ Does observable behavior match the pre-change baseline, including errors and effect order?
```

### 2. Follow Project Conventions

Simplification means making code more consistent with the codebase, not imposing external preferences. Before simplifying:

```
1. Read CLAUDE.md / project conventions
2. Study how neighboring code handles similar patterns
3. Match the project's style for:
   - Import ordering and module system
   - Function declaration style
   - Naming conventions
   - Error handling patterns
   - Type annotation depth
```

Simplification that breaks project consistency is not simplification — it's churn.

### 3. Prefer Clarity Over Cleverness

Explicit code is better than compact code when the compact version requires a mental pause to parse.

```typescript
// UNCLEAR: Dense ternary chain
const label = isNew ? 'New' : isUpdated ? 'Updated' : isArchived ? 'Archived' : 'Active';

// CLEAR: Readable mapping
function getStatusLabel(item: Item): string {
  if (item.isNew) return 'New';
  if (item.isUpdated) return 'Updated';
  if (item.isArchived) return 'Archived';
  return 'Active';
}
```

```typescript
// UNCLEAR: Chained reduces with inline logic
const result = items.reduce((acc, item) => ({
  ...acc,
  [item.id]: { ...acc[item.id], count: (acc[item.id]?.count ?? 0) + 1 }
}), {});

// CLEAR: Named intermediate step
const countById = new Map<string, number>();
for (const item of items) {
  countById.set(item.id, (countById.get(item.id) ?? 0) + 1);
}
```

### 4. Maintain Balance

Simplification has a failure mode: over-simplification. Watch for these traps:

- **Inlining too aggressively** — removing a helper that gave a concept a name makes the call site harder to read
- **Combining unrelated logic** — two simple functions merged into one complex function is not simpler
- **Removing "unnecessary" abstraction** — some abstractions exist for extensibility or testability, not complexity
- **Optimizing for line count** — fewer lines is not the goal; easier comprehension is

### 5. Scope to What Changed

Default to simplifying recently modified code. Avoid drive-by refactors of unrelated code unless explicitly asked to broaden scope. Unscoped simplification creates noise in diffs and risks unintended regressions.

## The Simplification Process

### Step 1: Understand Before Touching (Chesterton's Fence)

Before changing or removing anything, understand why it exists. This is Chesterton's Fence: if you see a fence across a road and don't understand why it's there, don't tear it down. First understand the reason, then decide if the reason still applies.

```
BEFORE SIMPLIFYING, ANSWER:
- What is this code's responsibility?
- What calls it? What does it call?
- What are the edge cases and error paths?
- Are there tests that define the expected behavior?
- Why might it have been written this way? (Performance? Platform constraint? Historical reason?)
- Check git blame: what was the original context for this code?
```

If you can't answer these, you're not ready to simplify. Read more context first.

### Step 2: Identify Simplification Opportunities

Scan for these patterns — each one is a concrete signal, not a vague smell:

**Structural complexity:**

| Pattern | Signal | Simplification |
|---------|--------|----------------|
| Deep nesting (3+ levels) | Hard to follow control flow | Extract conditions into guard clauses or helper functions |
| Long functions (50+ lines) | Multiple responsibilities | Split into focused functions with descriptive names |
| Nested ternaries | Requires mental stack to parse | Replace with if/else chains, switch, or lookup objects |
| Boolean parameter flags | `doThing(true, false, true)` | Replace with options objects or separate functions |
| Repeated conditionals | Same `if` check in multiple places | Extract to a well-named predicate function |

**Naming and readability:**

| Pattern | Signal | Simplification |
|---------|--------|----------------|
| Generic names | `data`, `result`, `temp`, `val`, `item` | Rename to describe the content: `userProfile`, `validationErrors` |
| Abbreviated names | `usr`, `cfg`, `btn`, `evt` | Use full words unless the abbreviation is universal (`id`, `url`, `api`) |
| Misleading names | Function named `get` that also mutates state | Rename to reflect actual behavior |
| Comments explaining "what" | `// increment counter` above `count++` | Delete the comment — the code is clear enough |
| Comments explaining "why" | `// Retry because the API is flaky under load` | Keep these — they carry intent the code can't express |

**Redundancy:**

| Pattern | Signal | Simplification |
|---------|--------|----------------|
| Duplicated logic | Same 5+ lines in multiple places | Extract to a shared function |
| Dead code | Unreachable branches, unused variables, commented-out blocks | Remove (after confirming it's truly dead) |
| Unnecessary abstractions | Wrapper that adds no value | Inline the wrapper, call the underlying function directly |
| Over-engineered patterns | Factory-for-a-factory, strategy-with-one-strategy | Replace with the simple direct approach |
| Redundant type assertions | Casting to a type that's already inferred | Remove the assertion |

### Step 3: Apply Changes Incrementally

Make one simplification at a time. Run focused tests after each step and affected checks once at the end. **Submit refactoring changes separately from feature or bug fix changes.** A PR that refactors and adds a feature is two PRs — split them.

```
FOR EACH SIMPLIFICATION:
1. Make the change
2. Run the focused checks for this step
3. Compare with the baseline before proceeding
4. On failure, inspect the diff and isolate the cause
```

Avoid batching multiple simplifications into a single untested change. If something breaks, you need to know which simplification caused it.

**The Rule of 500:** If a refactoring would touch more than 500 lines, invest in automation (codemods, sed scripts, AST transforms) rather than making the changes by hand. Manual edits at that scale are error-prone and exhausting to review.

### Step 4: Verify the Result

After all simplifications, step back and evaluate the whole:

```
COMPARE BEFORE AND AFTER:
- Is the simplified version genuinely easier to understand?
- Did you introduce any new patterns inconsistent with the codebase?
- Is the diff clean and reviewable?
- Would a teammate approve this change?
```

If clarity suffers, revise only your edits. Preserve unrelated work. Before any destructive Git operation, warn about irreversible loss and wait for separate informed confirmation repeating the exact command.

## Language-Specific Guidance

### TypeScript / JavaScript

```typescript
// SIMPLIFY: Unnecessary async wrapper
// Before
async function getUser(id: string): Promise<User> {
  return await userService.findById(id);
}
// After
function getUser(id: string): Promise<User> {
  return userService.findById(id);
}

// SIMPLIFY: Verbose conditional assignment
// Before
let displayName: string;
if (user.nickname) {
  displayName = user.nickname;
} else {
  displayName = user.fullName;
}
// After
const displayName = user.nickname || user.fullName;

// SIMPLIFY: Manual array building
// Before
const activeUsers: User[] = [];
for (const user of users) {
  if (user.isActive) {
    activeUsers.push(user);
  }
}
// After
const activeUsers = users.filter((user) => user.isActive);

// SIMPLIFY: Redundant boolean return
// Before
function isValid(input: string): boolean {
  if (input.length > 0 && input.length < 100) {
    return true;
  }
  return false;
}
// After
function isValid(input: string): boolean {
  return input.length > 0 && input.length < 100;
}
```

### Python

```python
# SIMPLIFY: Verbose dictionary building
# Before
result = {}
for item in items:
    result[item.id] = item.name
# After
result = {item.id: item.name for item in items}

# SIMPLIFY: Nested conditionals with early return
# Before
def process(data):
    if data is not None:
        if data.is_valid():
            if data.has_permission():
                return do_work(data)
            else:
                raise PermissionError("No permission")
        else:
            raise ValueError("Invalid data")
    else:
        raise TypeError("Data is None")
# After
def process(data):
    if data is None:
        raise TypeError("Data is None")
    if not data.is_valid():
        raise ValueError("Invalid data")
    if not data.has_permission():
        raise PermissionError("No permission")
    return do_work(data)
```

### React / JSX

```tsx
// SIMPLIFY: Verbose conditional rendering
// Before
function UserBadge({ user }: Props) {
  if (user.isAdmin) {
    return <Badge variant="admin">Admin</Badge>;
  } else {
    return <Badge variant="default">User</Badge>;
  }
}
// After
function UserBadge({ user }: Props) {
  const variant = user.isAdmin ? 'admin' : 'default';
  const label = user.isAdmin ? 'Admin' : 'User';
  return <Badge variant={variant}>{label}</Badge>;
}

// SIMPLIFY: Prop drilling through intermediate components
// Before — consider whether context or composition solves this better.
// This is a judgment call — flag it, don't auto-refactor.
```

## Common Rationalizations

| Rationalization | Reality |
|---|---|
| "It's working, no need to touch it" | Working code that's hard to read will be hard to fix when it breaks. Simplifying now saves time on every future change. |
| "Fewer lines is always simpler" | A 1-line nested ternary is not simpler than a 5-line if/else. Simplicity is about comprehension speed, not line count. |
| "I'll just quickly simplify this unrelated code too" | Unscoped simplification creates noisy diffs and risks regressions in code you didn't intend to change. Stay focused. |
| "The types make it self-documenting" | Types document structure, not intent. A well-named function explains *why* better than a type signature explains *what*. |
| "This abstraction might be useful later" | Don't preserve speculative abstractions. If it's not used now, it's complexity without value. Remove it and re-add when needed. |
| "The original author must have had a reason" | Maybe. Check git blame — apply Chesterton's Fence. But accumulated complexity often has no reason; it's just the residue of iteration under pressure. |
| "I'll refactor while adding this feature" | Separate refactoring from feature work. Mixed changes are harder to review, revert, and understand in history. |

## Red Flags

- Simplification that requires modifying tests to pass (you likely changed behavior)
- "Simplified" code that is longer and harder to follow than the original
- Renaming things to match your preferences rather than project conventions
- Removing error handling because "it makes the code cleaner"
- Simplifying code you don't fully understand
- Batching many simplifications into one large, hard-to-review commit
- Refactoring code outside the scope of the current task without being asked

## Verification

After completing a simplification pass:

- [ ] Affected checks pass and behavior matches a trustworthy baseline established before editing
- [ ] Build succeeds with no new warnings
- [ ] Linter/formatter passes (no style regressions)
- [ ] Each simplification is a reviewable, incremental change
- [ ] The diff is clean — no unrelated changes mixed in
- [ ] Simplified code follows project conventions (checked against CLAUDE.md or equivalent)
- [ ] No error handling was removed or weakened
- [ ] No dead code was left behind (unused imports, unreachable branches)
- [ ] A teammate or review agent would approve the change as a net improvement
````

</details>

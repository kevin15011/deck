# Flujo de trabajo y versiones con Git

**Cuándo usar este contenido** — Decidir cómo organizar commits atómicos, ramas, versiones o la resolución de conflictos.

[Índice de instrucciones](../README.md) · [Fuente](../../../crates/host/assets/session-skills.json) · [Licencia del paquete](../../../crates/host/assets/session-skills.LICENSE)

**Entrega bajo demanda.** La habilidad se carga por su identificador.

- Clave en el catálogo — `skills[name="git-workflow-and-versioning"].resources["SKILL.md"].text`
- SHA-256 — `7d13b6c1d07eb9befef1a79c2a849d36219318d08a7c7e8ee307edf88804a4c7`

## Traducción al español

> Traducción asistida por modelos locales. Para comprobar una condición o copiar un literal, consulte el original al final de la página.

**Descripción** — Planificar commits atómicos, ramas, control de versiones o resolución de conflictos.

- `name` — `git-workflow-and-versioning`



## Flujo de trabajo y control de versiones Git

### Sinopsis

Git es tu red de seguridad. Trata los commits como puntos de guardado, las ramas como sandboxes y el historial como documentación. Con los agentes de IA generando código a alta velocidad, el control de versiones disciplinado es el mecanismo que mantiene los cambios manejables, revisables y reversibles.

### Cuándo usar

Para decisiones sobre el flujo de trabajo con Git. Solo haga commits, publique o modifique el historial compartido cuando tenga autorización.

### Principios básicos

#### Desarrollo basado en la rama principal (recomendado)

Mantenga `main` siempre desplegable. Trabaje en ramas de características de corta duración que se fusionen en un plazo de 1 a 3 días. Las ramas de desarrollo de larga duración son costos ocultos — divergen, crean conflictos de fusión y retrasan la integración. La investigación de DORA muestra consistentemente que el desarrollo basado en tronco se correlaciona con equipos de ingeniería de alto rendimiento.

```
main ── ● ── ● ── ● ── ● ── ● ── ● ── ● ── ● ── ● ── (Siempre desplegable)
        ╲      ╱  ╲    ╱
         ● ── ● ─ ╱ ● ── ╱ ← ramas de características de corta duración ( 1 a 3 días)
```

Este es el valor predeterminado recomendado. Los equipos que utilizan gitflow o ramas de larga vida pueden adaptar los principios (commits atómicos, pequeños cambios, mensajes descriptivos) a su modelo de ramificación. — La disciplina de commit importa más que la estrategia de ramificación específica.

- **Las ramas de desarrollo son costos.** Cuanto más tiempo permanezca abierta una rama, mayor será el riesgo al fusionarla.
- **Las ramas de liberación son aceptables.** Cuando necesita estabilizar una liberación mientras el principal se mueve hacia adelante.
- **Prefiera los indicadores de funcionalidad a las ramas de larga duración.** Despliegue el trabajo incompleto con la función desactivada en vez de mantener una rama abierta durante semanas.

#### 1. Haga commits desde el principio y con frecuencia

Haga un commit por cada incremento que funcione. No acumule grandes cambios sin commit.

```
Patrón de trabajo:
  Implementar una parte → Probar → Verificar → Hacer commit → Continuar con la siguiente parte

No esto:
  Implementar todo → Espero que funcione → Commit gigante
```

Los commits conservan los cambios registrados. Proteja por separado el trabajo pendiente de commit.

#### 2. Commits atómicos

Cada commit hace una cosa lógica:

```
# Bueno: Cada commit es autocontenido
git log --oneline
a1b2c3d Agregar un punto final de creación de tareas con validación
d4e5f6g Agregar un componente de formulario de creación de tareas
h7i8j9k Conecte el formulario a API y añada el estado de carga
m1n2o3p Añadir pruebas de creación de tareas (unidad + integración)

# Malo: Todo mezclado
git log --oneline
x1y2z3a Añadir función de tarea, arreglar barra lateral, actualizar deps, refactorizar utils
```

#### 3. Mensajes descriptivos

Los mensajes de commit explican *por qué* se hizo el cambio, además de *qué* se cambió:

```
# Bueno: Explica la intención
feat: añadir validación de correo electrónico al punto final de registro

Evita que los formatos de correo electrónico no válidos lleguen a la base de datos.
Utiliza la validación de esquema Zod en el nivel de controlador de ruta,
coherente con los patrones de validación existentes en auth.ts.

# Malo: Describe lo que es obvio de la diferencia
actualización auth.ts
```

**Formato:**
```
<type>: <short description>

<optional body explaining why, not what>
```

**Tipos:**
- `feat` — Nueva característica
- `fix` — Corrección de error
- `refactor` — Cambio de código que no corrige un error ni agrega una característica
- `test` — Agregar o actualizar pruebas
- `docs` — Documentación solamente
- `chore` — Herramientas, dependencias, configuración

#### 4. Separe los cambios de distinta naturaleza

No combines los cambios de formato con los cambios de comportamiento. No combines los refactores con las características. Cada tipo de cambio debe ser un commit separado — Idealmente, un PR separado:

```
# Bueno: preocupaciones separadas
git commit -m "refactor: extract validation logic to shared utility"
git commit -m "feat: add phone number validation to registration"

# Malo: Preocupaciones mixtas
git commit -m "refactor validation and add phone number field"
```

**Separar el refactoring del trabajo de características.** Un cambio de refactorización y un cambio de característica son dos cambios diferentes — presentarlas por separado. Esto hace que cada cambio sea más fácil de revisar, revertir y comprender en la historia. Pequeñas limpiezas (cambiar el nombre de una variable) se pueden incluir en el commit de una funcionalidad a discreción del revisor.

#### 5. Tamaño de los cambios

Objetivo ~ 100 líneas por commit/PR. Los cambios que superen las ~ 1000 deben dividirse. Vea las estrategias de división en `code-review-and-quality` para saber cómo desglosar los cambios grandes.

```
~ 100 líneas  → Fácil de revisar, fácil de revertir
~ 300 líneas  → Aceptable para un solo cambio lógico
~ 1000 líneas → Dividir en cambios más pequeños
```

### Estrategia de ramificación

#### Ramas de características

```
main (siempre desplegable)
  │
  ├── feature/task-creation ← Una característica por rama
  ├── feature/user-settings ← Trabajo paralelo
  └── fix/duplicate-tasks ← Corrección de errores
```

- Rama desde `main` (o la rama predeterminada del equipo)
- Mantener las ramas de corta duración (fusionar dentro de 1 a 3 días) — Las ramas de larga duración son costos ocultos
- Eliminar ramas después de combinar
- Prefiere las banderas de características sobre las ramas de larga duración para características incompletas

#### Nombres de las ramas

```
feature/<short-description>   → feature/task-creation
fix/<short-description>       → fix/duplicate-tasks
chore/<short-description>     → chore/update-deps
refactor/<short-description>  → refactor/auth-module
```

### Trabajar con Worktrees

Para el trabajo paralelo de un agente de IA, usa git worktrees para ejecutar varias ramas simultáneamente:

```bash
# Create a worktree for a feature branch
git worktree add ../project-feature-a feature/task-creation
git worktree add ../project-feature-b feature/user-settings

# Each worktree is a separate directory with its own branch
# Agents can work in parallel without interfering
ls ../
  project/              ← main branch
  project-feature-a/    ← task-creation branch
  project-feature-b/    ← user-settings branch

# When done, merge and clean up
git worktree remove ../project-feature-a
```

Beneficios:
- Múltiples agentes pueden trabajar en diferentes características simultáneamente
- No se necesita conmutación de rama (cada directorio tiene su propia rama)
- Si un experimento falla, elimine el árbol de trabajo — nada se pierde
- Los cambios se aíslan hasta que se fusionan explícitamente

### El patrón de punto de guardado

```
El agente comienza a trabajar
    │
    ├── Hace un cambio
    │   ├── ¿Pasan las pruebas? → Hacer commit → Continuar
    │   └── ¿Falla la prueba? → Examinar el estado y el diff → Investigar
    │
    ├── Hace otro cambio
    │   ├── ¿Pasan las pruebas? → Hacer commit → Continuar
    │   └── ¿Falla la prueba? → Examinar el estado y el diff → Investigar
    │
    └── Característica completa → Todos los commits forman un historial limpio
```

Si algo falla, examine `git status`, `git diff` y `git diff --staged`. Conserve todo el trabajo pendiente. Antes de cualquier operación destructiva de Git, explique el efecto exacto y la pérdida irreversible. Espere un mensaje nuevo y separado en el que el usuario confirme que entiende las consecuencias y repita el comando exacto.

### Resúmenes de cambios

Después de cualquier modificación, proporcione un resumen estructurado. Esto facilita la revisión, documenta la disciplina del alcance y muestra los cambios no deseados:

```
CAMBIOS HECHOS:
- src/routes/tasks.ts : Se ha añadido middleware de validación al punto final POST
- src/lib/validation.ts : Se agregó TaskCreateSchema usando Zod

Cosas que no he tocado (intencionalmente):
- src/routes/auth.ts : Tiene una brecha de validación similar pero fuera del alcance
- src/middleware/error.ts : El formato de error puede ser mejorado (tarea separada)

PREOCUPACIONES POTENCIALES:
- El esquema Zod es estricto — Rechaza los campos adicionales. Confirme que esto es deseado.
- Se agregó zod como dependencia (72KB gzipped) — Ya en package.json
```

Este patrón detecta las suposiciones erróneas temprano y ofrece a los revisores un mapa claro del cambio. La sección "NO TOCAR" es especialmente importante — muestra que ejercitó disciplina de alcance y no realizó una renovación no solicitada.

### Controles previos al commit

Antes de cada commit:

```bash
# 1. Check what you're about to commit
git diff --staged

# 2. Ensure no secrets
git diff --staged | grep -i "password\|secret\|api_key\|token"
```

Compruebe los controles aplicables del proyecto y reutilice la evidencia coincidente según `deck-verification` si está disponible.

Automatiza esto con los ganchos git:

```json
// package.json (using lint-staged + husky)
{
  "lint-staged": {
    "*.{ts,tsx}": ["eslint --fix", "prettier --write"],
    "*.{json,md}": ["prettier --write"]
  }
}
```

### Manejo de archivos generados

- **Incluya archivos generados en el commit** solo si el proyecto los espera (e.g ., `package-lock.json` , Prisma migraciones)
- **No incluya en el commit** los archivos compilados (`dist/` , `.next/` ), archivos de entorno ( `.env` ), o IDE config ( `.vscode/settings.json` a menos que se compartan)
- **Tener un `.gitignore`** que cubre: `node_modules/`, `dist/`, `.env`, `.env.local`, `*.pem`

### Uso de Git para la depuración

```bash
# Find which commit introduced a bug
git bisect start
git bisect bad HEAD
git bisect good <known-good-commit>
# Git checkouts midpoints; run your test at each to narrow down

# View what changed recently
git log --oneline -20
git diff HEAD~5..HEAD -- src/

# Find who last changed a specific line
git blame src/services/task.ts

# Search commit messages for a keyword
git log --grep="validation" --oneline
```

### Justificaciones habituales

| Racionalización | Realidad |
|---|---|
| "Haré el commit cuando la función esté terminada" | Un commit gigante es imposible de revisar, depurar o revertir. Haga un commit por cada parte. |
| "El mensaje no importa" | Los mensajes son documentación. Usted (y los futuros agentes) tendrán que entender qué cambió y por qué. |
| "Lo aplastaré todo más tarde" | El squashing destruye la narrativa del desarrollo. Prefiere commits incrementales limpios desde el principio. |
| "Las ramas añaden sobrecarga" | Las ramas de corta duración son libres y evitan que el trabajo en conflicto choque. Las ramas de larga vida son el problema — se fusionan dentro de 1 a 3 días. |
| "Voy a dividir este cambio más tarde" | Los cambios grandes son más difíciles de revisar, más riesgosos de implementar y más difíciles de revertir. Divide antes de enviar, no después. |
| "No necesito un .gitignore" | Podría incluir `.env` con secretos de producción en un commit. Añada el archivo de exclusiones de inmediato. |

### Señales de alerta

- Grandes cambios sin commit que se acumulan
- Enviar mensajes como "arreglar", "actualizar", "misc"
- Cambios de formato mezclados con cambios de comportamiento
- No hay `.gitignore` en el proyecto
- Incluir `node_modules/`, `.env` o artefactos de compilación en un commit
- Ramas de larga vida que divergen significativamente de las principales
- Forzar a las ramas compartidas

### Verificación

Por cada commit:

- [ ] El commit contiene un único cambio lógico
- [ ] El mensaje explica el por qué, sigue las convenciones de tipo
- [ ] Se superan los controles obligatorios previos al commit
- [ ] No hay secretos en la diferencia
- [ ] No hay cambios de formato mezclados con cambios de comportamiento
- [ ] `.gitignore` cubre exclusiones estándar

## Original para cotejo

<details>
<summary>Comparar con el texto original íntegro</summary>

````text
---
name: git-workflow-and-versioning
description: Plan atomic commits, branches, versioning or conflict resolution.
---

# Git Workflow and Versioning

## Overview

Git is your safety net. Treat commits as save points, branches as sandboxes, and history as documentation. With AI agents generating code at high speed, disciplined version control is the mechanism that keeps changes manageable, reviewable, and reversible.

## When to Use

For Git workflow decisions. Only commit, publish or change shared history when authorized.

## Core Principles

### Trunk-Based Development (Recommended)

Keep `main` always deployable. Work in short-lived feature branches that merge back within 1-3 days. Long-lived development branches are hidden costs — they diverge, create merge conflicts, and delay integration. DORA research consistently shows trunk-based development correlates with high-performing engineering teams.

```
main ──●──●──●──●──●──●──●──●──●──  (always deployable)
        ╲      ╱  ╲    ╱
         ●──●─╱    ●──╱    ← short-lived feature branches (1-3 days)
```

This is the recommended default. Teams using gitflow or long-lived branches can adapt the principles (atomic commits, small changes, descriptive messages) to their branching model — the commit discipline matters more than the specific branching strategy.

- **Dev branches are costs.** Every day a branch lives, it accumulates merge risk.
- **Release branches are acceptable.** When you need to stabilize a release while main moves forward.
- **Feature flags > long branches.** Prefer deploying incomplete work behind flags rather than keeping it on a branch for weeks.

### 1. Commit Early, Commit Often

Each successful increment gets its own commit. Don't accumulate large uncommitted changes.

```
Work pattern:
  Implement slice → Test → Verify → Commit → Next slice

Not this:
  Implement everything → Hope it works → Giant commit
```

Commits preserve recorded changes. Protect uncommitted work separately.

### 2. Atomic Commits

Each commit does one logical thing:

```
# Good: Each commit is self-contained
git log --oneline
a1b2c3d Add task creation endpoint with validation
d4e5f6g Add task creation form component
h7i8j9k Connect form to API and add loading state
m1n2o3p Add task creation tests (unit + integration)

# Bad: Everything mixed together
git log --oneline
x1y2z3a Add task feature, fix sidebar, update deps, refactor utils
```

### 3. Descriptive Messages

Commit messages explain the *why*, not just the *what*:

```
# Good: Explains intent
feat: add email validation to registration endpoint

Prevents invalid email formats from reaching the database.
Uses Zod schema validation at the route handler level,
consistent with existing validation patterns in auth.ts.

# Bad: Describes what's obvious from the diff
update auth.ts
```

**Format:**
```
<type>: <short description>

<optional body explaining why, not what>
```

**Types:**
- `feat` — New feature
- `fix` — Bug fix
- `refactor` — Code change that neither fixes a bug nor adds a feature
- `test` — Adding or updating tests
- `docs` — Documentation only
- `chore` — Tooling, dependencies, config

### 4. Keep Concerns Separate

Don't combine formatting changes with behavior changes. Don't combine refactors with features. Each type of change should be a separate commit — and ideally a separate PR:

```
# Good: Separate concerns
git commit -m "refactor: extract validation logic to shared utility"
git commit -m "feat: add phone number validation to registration"

# Bad: Mixed concerns
git commit -m "refactor validation and add phone number field"
```

**Separate refactoring from feature work.** A refactoring change and a feature change are two different changes — submit them separately. This makes each change easier to review, revert, and understand in history. Small cleanups (renaming a variable) can be included in a feature commit at reviewer discretion.

### 5. Size Your Changes

Target ~100 lines per commit/PR. Changes over ~1000 lines should be split. See the splitting strategies in `code-review-and-quality` for how to break down large changes.

```
~100 lines  → Easy to review, easy to revert
~300 lines  → Acceptable for a single logical change
~1000 lines → Split into smaller changes
```

## Branching Strategy

### Feature Branches

```
main (always deployable)
  │
  ├── feature/task-creation    ← One feature per branch
  ├── feature/user-settings    ← Parallel work
  └── fix/duplicate-tasks      ← Bug fixes
```

- Branch from `main` (or the team's default branch)
- Keep branches short-lived (merge within 1-3 days) — long-lived branches are hidden costs
- Delete branches after merge
- Prefer feature flags over long-lived branches for incomplete features

### Branch Naming

```
feature/<short-description>   → feature/task-creation
fix/<short-description>       → fix/duplicate-tasks
chore/<short-description>     → chore/update-deps
refactor/<short-description>  → refactor/auth-module
```

## Working with Worktrees

For parallel AI agent work, use git worktrees to run multiple branches simultaneously:

```bash
# Create a worktree for a feature branch
git worktree add ../project-feature-a feature/task-creation
git worktree add ../project-feature-b feature/user-settings

# Each worktree is a separate directory with its own branch
# Agents can work in parallel without interfering
ls ../
  project/              ← main branch
  project-feature-a/    ← task-creation branch
  project-feature-b/    ← user-settings branch

# When done, merge and clean up
git worktree remove ../project-feature-a
```

Benefits:
- Multiple agents can work on different features simultaneously
- No branch switching needed (each directory has its own branch)
- If one experiment fails, delete the worktree — nothing is lost
- Changes are isolated until explicitly merged

## The Save Point Pattern

```
Agent starts work
    │
    ├── Makes a change
    │   ├── Test passes? → Commit → Continue
    │   └── Test fails? → Inspect status and diff → Investigate
    │
    ├── Makes another change
    │   ├── Test passes? → Commit → Continue
    │   └── Test fails? → Inspect status and diff → Investigate
    │
    └── Feature complete → All commits form a clean history
```

On failure inspect `git status`, `git diff` and `git diff --staged`. Preserve all pending work. Before any destructive Git operation, explain the exact effect and irreversible loss. Wait for a separate new message confirming understanding and repeating the exact command.

## Change Summaries

After any modification, provide a structured summary. This makes review easier, documents scope discipline, and surfaces unintended changes:

```
CHANGES MADE:
- src/routes/tasks.ts: Added validation middleware to POST endpoint
- src/lib/validation.ts: Added TaskCreateSchema using Zod

THINGS I DIDN'T TOUCH (intentionally):
- src/routes/auth.ts: Has similar validation gap but out of scope
- src/middleware/error.ts: Error format could be improved (separate task)

POTENTIAL CONCERNS:
- The Zod schema is strict — rejects extra fields. Confirm this is desired.
- Added zod as a dependency (72KB gzipped) — already in package.json
```

This pattern catches wrong assumptions early and gives reviewers a clear map of the change. The "DIDN'T TOUCH" section is especially important — it shows you exercised scope discipline and didn't go on an unsolicited renovation.

## Pre-Commit Hygiene

Before every commit:

```bash
# 1. Check what you're about to commit
git diff --staged

# 2. Ensure no secrets
git diff --staged | grep -i "password\|secret\|api_key\|token"
```

Check applicable project gates and reuse matching evidence under `deck-verification` when available.

Automate this with git hooks:

```json
// package.json (using lint-staged + husky)
{
  "lint-staged": {
    "*.{ts,tsx}": ["eslint --fix", "prettier --write"],
    "*.{json,md}": ["prettier --write"]
  }
}
```

## Handling Generated Files

- **Commit generated files** only if the project expects them (e.g., `package-lock.json`, Prisma migrations)
- **Don't commit** build output (`dist/`, `.next/`), environment files (`.env`), or IDE config (`.vscode/settings.json` unless shared)
- **Have a `.gitignore`** that covers: `node_modules/`, `dist/`, `.env`, `.env.local`, `*.pem`

## Using Git for Debugging

```bash
# Find which commit introduced a bug
git bisect start
git bisect bad HEAD
git bisect good <known-good-commit>
# Git checkouts midpoints; run your test at each to narrow down

# View what changed recently
git log --oneline -20
git diff HEAD~5..HEAD -- src/

# Find who last changed a specific line
git blame src/services/task.ts

# Search commit messages for a keyword
git log --grep="validation" --oneline
```

## Common Rationalizations

| Rationalization | Reality |
|---|---|
| "I'll commit when the feature is done" | One giant commit is impossible to review, debug, or revert. Commit each slice. |
| "The message doesn't matter" | Messages are documentation. Future you (and future agents) will need to understand what changed and why. |
| "I'll squash it all later" | Squashing destroys the development narrative. Prefer clean incremental commits from the start. |
| "Branches add overhead" | Short-lived branches are free and prevent conflicting work from colliding. Long-lived branches are the problem — merge within 1-3 days. |
| "I'll split this change later" | Large changes are harder to review, riskier to deploy, and harder to revert. Split before submitting, not after. |
| "I don't need a .gitignore" | Until `.env` with production secrets gets committed. Set it up immediately. |

## Red Flags

- Large uncommitted changes accumulating
- Commit messages like "fix", "update", "misc"
- Formatting changes mixed with behavior changes
- No `.gitignore` in the project
- Committing `node_modules/`, `.env`, or build artifacts
- Long-lived branches that diverge significantly from main
- Force-pushing to shared branches

## Verification

For every commit:

- [ ] Commit does one logical thing
- [ ] Message explains the why, follows type conventions
- [ ] Required pre-commit checks pass
- [ ] No secrets in the diff
- [ ] No formatting-only changes mixed with behavior changes
- [ ] `.gitignore` covers standard exclusions
````

</details>

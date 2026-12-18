# Documentación y decisiones de arquitectura

**Cuándo usar este contenido** — Registrar decisiones técnicas y sus motivos para futuras consultas.

[Índice de instrucciones](../README.md) · [Fuente](../../../crates/host/assets/session-skills.json) · [Licencia del paquete](../../../crates/host/assets/session-skills.LICENSE)

**Entrega bajo demanda.** La habilidad se carga por su identificador.

- Clave en el catálogo — `skills[name="documentation-and-adrs"].resources["SKILL.md"].text`
- SHA-256 — `79122dcdbef757fde729e5b9c965750971c5c2f976a3a58fff05d55ae99017e3`

## Traducción al español

> Traducción asistida por modelos locales. Para comprobar una condición o copiar un literal, consulte el original al final de la página.

**Descripción** — Úselo al tomar decisiones arquitectónicas, cambiar API públicas, características de envío o cuando necesite registrar el contexto que los futuros ingenieros y agentes necesitarán para comprender la base de código.

- `name` — `documentation-and-adrs`



## Documentación y ADRs

### Sinopsis

Documentar decisiones, no solo código. La documentación más valiosa captura el *why* — contexto, las limitaciones y las compensaciones que llevaron a una decisión. El código muestra que *what* fue construido; la documentación explica *why it was built this way* y *what alternatives were considered*. Este contexto es esencial para los futuros humanos y agentes que trabajan en la base de código.

### Cuándo usar

- Tomando una decisión arquitectónica significativa
- Elegir entre enfoques competitivos
- Agregar o cambiar un API público
- Envío de una característica que cambia el comportamiento de cara al usuario
- Incorporar nuevos miembros del equipo (o agentes) al proyecto
- Cuando te encuentras explicando lo mismo repetidamente

**Cuando no se debe usar:** No documente el código obvio. No agregues comentarios que repitan lo que el código ya dice. No escribas documentos para prototipos desechables.

### Registros de decisión de arquitectura (ADR)

Los ADR capturan el razonamiento detrás de decisiones técnicas significativas. Es la documentación de mayor valor que puedes escribir.

#### Cuándo escribir un ADR

- Elegir un marco, biblioteca o dependencia principal
- Diseño de un modelo de datos o esquema de base de datos
- Selección de una estrategia de autenticación
- Decidir sobre una arquitectura API (REST vs. GraphQL vs. tRPC )
- Elegir entre herramientas de construcción, plataformas de alojamiento o infraestructura
- Cualquier decisión que sería costosa de revertir

#### Plantilla ADR

Almacenar ADRs en `docs/decisions/` con numeración secuencial:

```markdown
# ADR -001 : Usar PostgreSQL para la base de datos principal

## Situación
Aceptado | Sustituido por ADR-XXX | Desaprobado

Al sustituir una decisión, compruebe que cada registro enlaza al otro.

## Fecha
2025-01-15

## Contexto
Necesitamos una base de datos primaria para la aplicación de administración de tareas. Principales requisitos:
- Modelo de datos relacionales (usuarios, tareas, equipos con relaciones)
- Transacciones ACID para cambios de estado de tarea
- Soporte para la búsqueda de texto completo en el contenido de la tarea
- Hosting gestionado disponible (para equipos pequeños, capacidad de operaciones limitada)

## Decisión
Utilice PostgreSQL con Prisma ORM.

## Alternativas consideradas

### MongoDB
- Pros: Esquema flexible, fácil de empezar
- Contras: Nuestros datos son inherentemente relacionales; necesitaríamos gestionar las relaciones manualmente
- Rechazado: Los datos relacionales en un almacén de documentos conducen a uniones complejas o duplicación de datos

### SQLite
- Pros: Configuración cero, incrustado, rápido para las lecturas
- Contras: Soporte de escritura concurrente limitado, no hay hosting administrado para producción
- Rechazado: No es adecuado para aplicaciones web multiusuario en producción

### MySQL
- Pros: Muy buena calidad de sonido
- Contras: PostgreSQL tiene mejor soporte para JSON, búsqueda de texto completo y herramientas de ecosistema
- Rechazado: PostgreSQL es el mejor ajuste para nuestros requisitos de características

## Consecuencias
- Prisma proporciona acceso a bases de datos y gestión de la migración seguros para el tipo
- Podemos usar la búsqueda de texto completo de PostgreSQL en lugar de agregar Elasticsearch
- El equipo necesita PostgreSQL conocimientos (habilidad estándar, bajo riesgo)
- Alojamiento en servicio administrado (Supabase, Neon o RDS)
```

#### Ciclo de vida ADR

```
PROPUESTA → ACEPTADO → (APOYO O DEPRECADO)
```

- **No borres ADRs antiguos.** Capturan el contexto histórico.
- Cuando una decisión cambia, escriba un nuevo ADR que haga referencia y sustituya al anterior.

### Documentación en línea

#### Cuándo comentar

Comenta el *why*, no el *what* :

```typescript
// BAD: Restates the code
// Increment counter by 1
counter += 1;

// GOOD: Explains non-obvious intent
// Rate limit uses a sliding window — reset counter at window boundary,
// not on a fixed schedule, to prevent burst attacks at window edges
if (now - windowStart > WINDOW_SIZE_MS) {
  counter = 0;
  windowStart = now;
}
```

#### Cuando no comentar

```typescript
// Don't comment self-explanatory code
function calculateTotal(items: CartItem[]): number {
  return items.reduce((sum, item) => sum + item.price * item.quantity, 0);
}

// Don't leave TODO comments for things you should just do now
// TODO: add error handling  ← Just add it

// Don't leave commented-out code
// const oldImplementation = () => { ... }  ← Delete it, git has history
```

#### Documento conocido Gotchas

```typescript
/**
 * IMPORTANT: This function must be called before the first render.
 * If called after hydration, it causes a flash of unstyled content
 * because the theme context isn't available during SSR.
 *
 * See ADR-003 for the full design rationale.
 */
export function initializeTheme(theme: Theme): void {
  // ...
}
```

### Documentación API

Para API públicas (REST, GraphQL, interfaces de biblioteca):

#### En línea con los tipos (preferido para TypeScript)

```typescript
/**
 * Creates a new task.
 *
 * @param input - Task creation data (title required, description optional)
 * @returns The created task with server-generated ID and timestamps
 * @throws {ValidationError} If title is empty or exceeds 200 characters
 * @throws {AuthenticationError} If the user is not authenticated
 *
 * @example
 * const task = await createTask({ title: 'Buy groceries' });
 * console.log(task.id); // "task_abc123"
 */
export async function createTask(input: CreateTaskInput): Promise<Task> {
  // ...
}
```

#### OpenAPI / Swagger para las API REST

```yaml
paths:
  /api/tasks:
    post:
      summary: Create a task
      requestBody:
        required: true
        content:
          application/json:
            schema:
              $ref: '#/components/schemas/CreateTaskInput'
      responses:
        '201':
          description: Task created
          content:
            application/json:
              schema:
                $ref: '#/components/schemas/Task'
        '422':
          description: Validation error
```

### Estructura de README

Cada proyecto debe tener un README que cubra:

```markdown
# Nombre del proyecto

Descripción de un párrafo de lo que hace este proyecto.

## Inicio rápido
1. Clonar el repositorio
2. Instalar dependencias: `npm install`
3. Configurar el entorno: `cp .env.example .env`
4. Ejecute el servidor de desarrollo: `npm run dev`

## Comandos
| Comando | Descripción |
|---------|-------------|
| `npm run dev` | Iniciar servidor de desarrollo |
| `npm test` | Ejecutar pruebas |
| `npm run build` | Construcción de producción |
| `npm run lint` | Ejecutar linter |

## Arquitectura
Breve descripción de la estructura del proyecto y las decisiones clave de diseño.
Enlace a ADRs para más detalles.

## Contribución
Cómo contribuir, normas de codificación, proceso de relaciones públicas.
```

### Mantenimiento Changelog

Para características enviadas:

```markdown
# Registro de cambios

## [1.2.0] - 2025-01-20
### Añadido
- Compartir tareas: los usuarios pueden compartir tareas con los miembros del equipo ( #123 )
- Notificaciones por correo electrónico para asignaciones de tareas ( #124 )

### Fijo
- Tareas duplicadas que aparecen al hacer clic rápidamente en el botón crear ( #125 )

### Cambiado
- La lista de tareas ahora carga elementos 50 por página (antes 20) para mejorar UX ( #126)
```

### Documentación para agentes

Consideración especial para el contexto de los agentes de IA:

- **CLAUDE.md / archivos de reglas** — Documente las convenciones del proyecto para que los agentes las sigan
- **Archivos de especificaciones** — Mantén las especificaciones actualizadas para que los agentes construyan lo correcto
- **ADRs** — Ayudar a los agentes a entender por qué se tomaron decisiones pasadas (evita volver a decidir)
- **Gotchas en línea** — Evitar que los agentes caigan en trampas conocidas

### Justificaciones habituales

| Racionalización | Realidad |
|---|---|
| "El código se auto-documenta" | El código muestra qué. No muestra por qué, qué alternativas fueron rechazadas o qué restricciones se aplican. |
| "Escribimos documentos cuando el API se estabilice" | Las API se estabilizan más rápido cuando las documenta. El documento es la primera prueba del diseño. |
| "Nadie lee los documentos" | Los agentes lo hacen. Los futuros ingenieros lo hacen. Su auto 3-months-later lo hace. |
| "Los ADRs son gastos generales" | Un ADR de 10 minutos impide un debate de 2 horas sobre la misma decisión seis meses después. |
| "Comentarios desactualizados" | Los comentarios sobre *why* son estables. Comentarios en *what* get desactualizado — Por eso sólo escribes lo primero. |

### Señales de alerta

- Decisiones arquitectónicas sin fundamento escrito
- API públicas sin documentación ni tipos
- README que no explica cómo ejecutar el proyecto
- Código comentado en lugar de borrado
- Comentarios que han estado ahí durante semanas
- No hay ADR en un proyecto con opciones arquitectónicas significativas
- Documentación que repita el código en lugar de explicar la intención

### Verificación

Después de documentar:

- [ ] Existen ADRs para todas las decisiones arquitectónicas significativas
- [ ] README cubre el inicio rápido, los comandos y la visión general de la arquitectura
- [ ] Las funciones API tienen documentación de parámetros y tipo de retorno
- [ ] Los gotchas conocidos están documentados en línea donde importan
- [ ] No hay comentarios Código permanece
- [ ] Los archivos de reglas (CLAUDE.md etc.) son actuales y precisos

## Original para cotejo

<details>
<summary>Comparar con el texto original íntegro</summary>

````text
---
name: documentation-and-adrs
description: Records decisions and documentation. Use when making architectural decisions, changing public APIs, shipping features, or when you need to record context that future engineers and agents will need to understand the codebase.
---

# Documentation and ADRs

## Overview

Document decisions, not just code. The most valuable documentation captures the *why* — the context, constraints, and trade-offs that led to a decision. Code shows *what* was built; documentation explains *why it was built this way* and *what alternatives were considered*. This context is essential for future humans and agents working in the codebase.

## When to Use

- Making a significant architectural decision
- Choosing between competing approaches
- Adding or changing a public API
- Shipping a feature that changes user-facing behavior
- Onboarding new team members (or agents) to the project
- When you find yourself explaining the same thing repeatedly

**When NOT to use:** Don't document obvious code. Don't add comments that restate what the code already says. Don't write docs for throwaway prototypes.

## Architecture Decision Records (ADRs)

ADRs capture the reasoning behind significant technical decisions. They're the highest-value documentation you can write.

### When to Write an ADR

- Choosing a framework, library, or major dependency
- Designing a data model or database schema
- Selecting an authentication strategy
- Deciding on an API architecture (REST vs. GraphQL vs. tRPC)
- Choosing between build tools, hosting platforms, or infrastructure
- Any decision that would be expensive to reverse

### ADR Template

Store ADRs in `docs/decisions/` with sequential numbering:

```markdown
# ADR-001: Use PostgreSQL for primary database

## Status
Accepted | Superseded by ADR-XXX | Deprecated

When superseding a decision, verify links from both records to each other.

## Date
2025-01-15

## Context
We need a primary database for the task management application. Key requirements:
- Relational data model (users, tasks, teams with relationships)
- ACID transactions for task state changes
- Support for full-text search on task content
- Managed hosting available (for small team, limited ops capacity)

## Decision
Use PostgreSQL with Prisma ORM.

## Alternatives Considered

### MongoDB
- Pros: Flexible schema, easy to start with
- Cons: Our data is inherently relational; would need to manage relationships manually
- Rejected: Relational data in a document store leads to complex joins or data duplication

### SQLite
- Pros: Zero configuration, embedded, fast for reads
- Cons: Limited concurrent write support, no managed hosting for production
- Rejected: Not suitable for multi-user web application in production

### MySQL
- Pros: Mature, widely supported
- Cons: PostgreSQL has better JSON support, full-text search, and ecosystem tooling
- Rejected: PostgreSQL is the better fit for our feature requirements

## Consequences
- Prisma provides type-safe database access and migration management
- We can use PostgreSQL's full-text search instead of adding Elasticsearch
- Team needs PostgreSQL knowledge (standard skill, low risk)
- Hosting on managed service (Supabase, Neon, or RDS)
```

### ADR Lifecycle

```
PROPOSED → ACCEPTED → (SUPERSEDED or DEPRECATED)
```

- **Don't delete old ADRs.** They capture historical context.
- When a decision changes, write a new ADR that references and supersedes the old one.

## Inline Documentation

### When to Comment

Comment the *why*, not the *what*:

```typescript
// BAD: Restates the code
// Increment counter by 1
counter += 1;

// GOOD: Explains non-obvious intent
// Rate limit uses a sliding window — reset counter at window boundary,
// not on a fixed schedule, to prevent burst attacks at window edges
if (now - windowStart > WINDOW_SIZE_MS) {
  counter = 0;
  windowStart = now;
}
```

### When NOT to Comment

```typescript
// Don't comment self-explanatory code
function calculateTotal(items: CartItem[]): number {
  return items.reduce((sum, item) => sum + item.price * item.quantity, 0);
}

// Don't leave TODO comments for things you should just do now
// TODO: add error handling  ← Just add it

// Don't leave commented-out code
// const oldImplementation = () => { ... }  ← Delete it, git has history
```

### Document Known Gotchas

```typescript
/**
 * IMPORTANT: This function must be called before the first render.
 * If called after hydration, it causes a flash of unstyled content
 * because the theme context isn't available during SSR.
 *
 * See ADR-003 for the full design rationale.
 */
export function initializeTheme(theme: Theme): void {
  // ...
}
```

## API Documentation

For public APIs (REST, GraphQL, library interfaces):

### Inline with Types (Preferred for TypeScript)

```typescript
/**
 * Creates a new task.
 *
 * @param input - Task creation data (title required, description optional)
 * @returns The created task with server-generated ID and timestamps
 * @throws {ValidationError} If title is empty or exceeds 200 characters
 * @throws {AuthenticationError} If the user is not authenticated
 *
 * @example
 * const task = await createTask({ title: 'Buy groceries' });
 * console.log(task.id); // "task_abc123"
 */
export async function createTask(input: CreateTaskInput): Promise<Task> {
  // ...
}
```

### OpenAPI / Swagger for REST APIs

```yaml
paths:
  /api/tasks:
    post:
      summary: Create a task
      requestBody:
        required: true
        content:
          application/json:
            schema:
              $ref: '#/components/schemas/CreateTaskInput'
      responses:
        '201':
          description: Task created
          content:
            application/json:
              schema:
                $ref: '#/components/schemas/Task'
        '422':
          description: Validation error
```

## README Structure

Every project should have a README that covers:

```markdown
# Project Name

One-paragraph description of what this project does.

## Quick Start
1. Clone the repo
2. Install dependencies: `npm install`
3. Set up environment: `cp .env.example .env`
4. Run the dev server: `npm run dev`

## Commands
| Command | Description |
|---------|-------------|
| `npm run dev` | Start development server |
| `npm test` | Run tests |
| `npm run build` | Production build |
| `npm run lint` | Run linter |

## Architecture
Brief overview of the project structure and key design decisions.
Link to ADRs for details.

## Contributing
How to contribute, coding standards, PR process.
```

## Changelog Maintenance

For shipped features:

```markdown
# Changelog

## [1.2.0] - 2025-01-20
### Added
- Task sharing: users can share tasks with team members (#123)
- Email notifications for task assignments (#124)

### Fixed
- Duplicate tasks appearing when rapidly clicking create button (#125)

### Changed
- Task list now loads 50 items per page (was 20) for better UX (#126)
```

## Documentation for Agents

Special consideration for AI agent context:

- **CLAUDE.md / rules files** — Document project conventions so agents follow them
- **Spec files** — Keep specs updated so agents build the right thing
- **ADRs** — Help agents understand why past decisions were made (prevents re-deciding)
- **Inline gotchas** — Prevent agents from falling into known traps

## Common Rationalizations

| Rationalization | Reality |
|---|---|
| "The code is self-documenting" | Code shows what. It doesn't show why, what alternatives were rejected, or what constraints apply. |
| "We'll write docs when the API stabilizes" | APIs stabilize faster when you document them. The doc is the first test of the design. |
| "Nobody reads docs" | Agents do. Future engineers do. Your 3-months-later self does. |
| "ADRs are overhead" | A 10-minute ADR prevents a 2-hour debate about the same decision six months later. |
| "Comments get outdated" | Comments on *why* are stable. Comments on *what* get outdated — that's why you only write the former. |

## Red Flags

- Architectural decisions with no written rationale
- Public APIs with no documentation or types
- README that doesn't explain how to run the project
- Commented-out code instead of deletion
- TODO comments that have been there for weeks
- No ADRs in a project with significant architectural choices
- Documentation that restates the code instead of explaining intent

## Verification

After documenting:

- [ ] ADRs exist for all significant architectural decisions
- [ ] README covers quick start, commands, and architecture overview
- [ ] API functions have parameter and return type documentation
- [ ] Known gotchas are documented inline where they matter
- [ ] No commented-out code remains
- [ ] Rules files (CLAUDE.md etc.) are current and accurate
````

</details>

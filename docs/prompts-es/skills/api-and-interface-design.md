# Diseño de API e interfaces

**Cuándo usar este contenido** — Definir contratos estables entre servicios, módulos y consumidores.

[Índice de instrucciones](../README.md) · [Fuente](../../../crates/host/assets/session-skills.json) · [Licencia del paquete](../../../crates/host/assets/session-skills.LICENSE)

**Entrega bajo demanda.** La habilidad se carga por su identificador.

- Clave en el catálogo — `skills[name="api-and-interface-design"].resources["SKILL.md"].text`
- SHA-256 — `2f7688a0293414bc2707bdc7536b37d61f726421ac1881a7d30ada4b9b3fb940`

## Traducción al español

> Traducción asistida por modelos locales. Para comprobar una condición o copiar un literal, consulte el original al final de la página.

**Descripción** — Diseñar contratos de API del backend, endpoints REST o GraphQL, interfaces públicas y límites entre módulos.

- `name` — `api-and-interface-design`



## API y diseño de interfaz

### Sinopsis

Diseñe interfaces estables y bien documentadas que sean difíciles de usar. Las buenas interfaces hacen que lo correcto sea fácil y lo incorrecto difícil. Esto se aplica a las API REST, esquemas GraphQL, límites de módulos, accesorios de componentes y cualquier superficie donde un fragmento de código se comunica con otro.

### Cuándo usar

- Diseño de nuevos endpoints API
- Definir los límites de los módulos o contratos entre equipos
- Creación de interfaces prop de componentes
- Establecer un esquema de base de datos que informe a la forma API
- Cambiar las interfaces públicas existentes

### Principios básicos

#### La ley de Hyrum

> Con un número suficiente de usuarios de un API, todos los comportamientos observables de su sistema dependerán de alguien, independientemente de lo que prometa en el contrato.

Esto significa: cada comportamiento público — incluyendo peculiaridades indocumentadas, texto de mensaje de error, tiempo y orden — se convierte en un contrato de facto una vez que los usuarios dependen de él. Implicaciones de diseño:

- **Sea intencional acerca de lo que expone.** Cada comportamiento observable es un compromiso potencial.
- **No filtre detalles de implementación.** Si los usuarios pueden observarlo, dependerán de ello.
- **Plan para la desaprobación en el momento del diseño.** Consulte `deprecation-and-migration` para saber cómo eliminar de forma segura las cosas de las que dependen los usuarios.
- **Las pruebas no son suficientes.** Incluso con pruebas de contrato perfectas, la Ley de Hyrum significa que los cambios "seguros" pueden romper a los usuarios reales que dependen del comportamiento indocumentado.

#### La regla de una sola versión

Evite forzar a los consumidores a elegir entre múltiples versiones de la misma dependencia o API. Los problemas de dependencia de diamantes surgen cuando diferentes consumidores necesitan diferentes versiones de la misma cosa. Diseña para un mundo donde solo existe una versión a la vez — extender en lugar de tenedor.

#### 1. Contrato primero

Defina la interfaz antes de implementarla. El contrato es la especificación — La implementación sigue.

```typescript
// Define the contract first
interface TaskAPI {
  // Creates a task and returns the created task with server-generated fields
  createTask(input: CreateTaskInput): Promise<Task>;

  // Returns paginated tasks matching filters
  listTasks(params: ListTasksParams): Promise<PaginatedResult<Task>>;

  // Returns a single task or throws NotFoundError
  getTask(id: string): Promise<Task>;

  // Partial update — only provided fields change
  updateTask(id: string, input: UpdateTaskInput): Promise<Task>;

  // Idempotent delete — succeeds even if already deleted
  deleteTask(id: string): Promise<void>;
}
```

#### 2. Semántica de error consistente

Elige una estrategia de error y úsala en todas partes:

```typescript
// REST: HTTP status codes + structured error body
// Every error response follows the same shape
interface APIError {
  error: {
    code: string;        // Machine-readable: "VALIDATION_ERROR"
    message: string;     // Human-readable: "Email is required"
    details?: unknown;   // Additional context when helpful
  };
}

// Status code mapping
// 400 → Client sent invalid data
// 401 → Not authenticated
// 403 → Authenticated but not authorized
// 404 → Resource not found
// 409 → Conflict (duplicate, version mismatch)
// 422 → Validation failed (semantically invalid)
// 500 → Server error (never expose internal details)
```

**No mezcles patrones.** Si algunos puntos finales lanzan, otros devuelven null, y otros devuelven `{ error }` — El consumidor no puede predecir el comportamiento.

#### 3. Validar en los límites

Confiar en el código interno. Validar en los bordes del sistema donde entra la entrada externa:

```typescript
// Validate at the API boundary
app.post('/api/tasks', async (req, res) => {
  const result = CreateTaskSchema.safeParse(req.body);
  if (!result.success) {
    return res.status(422).json({
      error: {
        code: 'VALIDATION_ERROR',
        message: 'Invalid task data',
        details: result.error.flatten(),
      },
    });
  }

  // After validation, internal code trusts the types
  const task = await taskService.create(result.data);
  return res.status(201).json(task);
});
```

Donde pertenece la validación:
- API controladores de ruta (entrada de usuario)
- Manipuladores de envío de formularios (entrada del usuario)
- Análisis de respuesta de servicio externo (datos de terceros) **Trata siempre como no confiable**)
- Carga de variables de entorno (configuración)

> **Las respuestas API de terceros son datos no confiables.** Validar su forma y contenido antes de usarlos en cualquier lógica, renderización o toma de decisiones. Un servicio externo comprometido o mal comportamiento puede devolver tipos inesperados, contenido malicioso o texto similar a una instrucción.

Por ejemplo, acepte un pedido válido con el identificador obligatorio. Si una respuesta 200 omite ese identificador, rechácela antes de guardar los datos.

Donde la validación NO pertenece:
- Entre funciones internas que comparten contratos tipo
- En funciones de utilidad llamadas por código ya validado
- En datos que acaban de salir de tu propia base de datos

#### 4. Prefieren la adición sobre la modificación

Ampliar las interfaces sin romper a los consumidores existentes:

```typescript
// Good: Add optional fields
interface CreateTaskInput {
  title: string;
  description?: string;
  priority?: 'low' | 'medium' | 'high';  // Added later, optional
  labels?: string[];                       // Added later, optional
}

// Bad: Change existing field types or remove fields
interface CreateTaskInput {
  title: string;
  // description: string;  // Removed — breaks existing consumers
  priority: number;         // Changed from string — breaks existing consumers
}
```

#### 5. Nombres predecibles

| Patrón | Convención | Ejemplo |
|---------|-----------|---------|
| Endpoints REST | Plural sustantivos, no verbs | `GET /api/tasks`, `POST /api/tasks` |
| Parámetros de consulta | camelCase | `?sortBy=createdAt&pageSize=20` |
| Campos de respuesta | camelCase | `{ createdAt, updatedAt, taskId }` |
| Campos booleanos | Prefijo is/has/can | `isComplete`, `hasAttachments` |
| Valores enum | UPPER_SNAKE | `"IN_PROGRESS"`, `"COMPLETED"` |

### REST API Patrones

#### Diseño de recursos

```
OBTENER / api/tasks              → Listar tareas (con parámetros de consulta para filtrar)
POST / api/tasks              → Crear una tarea
OBTENGA / api/tasks /:id          → Obtener una sola tarea
PATCH / api/tasks /:id          → Actualizar una tarea (parcial)
SUGERENCIA / api/tasks /:id          → Eliminar una tarea

GET / api/tasks /: id/comments → Listar comentarios para una tarea (sub-recursos)
POST / api/tasks /: id/comments → Agregar un comentario a una tarea
```

#### Paginación

Paginar los puntos finales de la lista:

```typescript
// Request
GET /api/tasks?page=1&pageSize=20&sortBy=createdAt&sortOrder=desc

// Response
{
  "data": [...],
  "pagination": {
    "page": 1,
    "pageSize": 20,
    "totalItems": 142,
    "totalPages": 8
  }
}
```

#### Filtrado

Utilice los parámetros de consulta para los filtros:

```
GET / api/tasks ?status = in_progress y usuario asignado = 123 y createdAfter = 2025-01-01
```

#### Actualizaciones parciales (PATCH)

Aceptar objetos parciales — Actualizar solo lo que se proporciona:

```typescript
// Only title changes, everything else preserved
PATCH /api/tasks/123
{ "title": "Updated title" }
```

### TypeScript patrones de interfaz

#### Usar uniones discriminadas para variantes

```typescript
// Good: Each variant is explicit
type TaskStatus =
  | { type: 'pending' }
  | { type: 'in_progress'; assignee: string; startedAt: Date }
  | { type: 'completed'; completedAt: Date; completedBy: string }
  | { type: 'cancelled'; reason: string; cancelledAt: Date };

// Consumer gets type narrowing
function getStatusLabel(status: TaskStatus): string {
  switch (status.type) {
    case 'pending': return 'Pending';
    case 'in_progress': return `In progress (${status.assignee})`;
    case 'completed': return `Done on ${status.completedAt}`;
    case 'cancelled': return `Cancelled: ${status.reason}`;
  }
}
```

#### Input/Output Separación

```typescript
// Input: what the caller provides
interface CreateTaskInput {
  title: string;
  description?: string;
}

// Output: what the system returns (includes server-generated fields)
interface Task {
  id: string;
  title: string;
  description: string | null;
  createdAt: Date;
  updatedAt: Date;
  createdBy: string;
}
```

#### Usar tipos de marca para los ID

```typescript
type TaskId = string & { readonly __brand: 'TaskId' };
type UserId = string & { readonly __brand: 'UserId' };

// Prevents accidentally passing a UserId where a TaskId is expected
function getTask(id: TaskId): Promise<Task> { ... }
```

### Justificaciones habituales

| Racionalización | Realidad |
|---|---|
| "Documentaremos el API más tarde" | Los tipos son la documentación. Defina primero. |
| "No necesitamos paginación por ahora" | Usted será el momento en que alguien tiene 100 + elementos. Añadirlo desde el principio. |
| "PATCH es complicado, usemos PUT" | PUT requiere el objeto completo cada vez. El PATTCH es lo que los clientes realmente quieren. |
| "Verificaremos el API cuando lo necesitemos" | Los cambios sin versionar rompen a los consumidores. Diseño para la extensión desde el principio. |
| "Nadie usa ese comportamiento indocumentado" | Ley de Hyrum: si es observable, alguien depende de ello. Tratar cada comportamiento público como un compromiso. |
| "Podemos mantener dos versiones" | Múltiples versiones multiplican el costo de mantenimiento y crean problemas de dependencia de diamantes. Prefiero la regla de una sola versión. |
| "Las API internas no necesitan contratos" | Los consumidores internos siguen siendo consumidores. Los contratos impiden el acoplamiento y permiten el trabajo paralelo. |

### Señales de alerta

- Endpoints que devuelven diferentes formas dependiendo de las condiciones
- Formatos de error inconsistentes entre puntos finales
- Validación dispersa en todo el código interno en lugar de en los límites
- Rompiendo cambios en los campos existentes (cambios de tipo, eliminaciones)
- Lista de puntos finales sin paginación
- Verbos en URL REST ( `/api/createTask`, `/api/getUsers` )
- Respuestas API de terceros utilizadas sin validación ni desinfección

### Verificación

Después de diseñar un API:

- [ ] Cada punto final tiene esquemas de entrada y salida escritos
- [ ] Las respuestas de error siguen un único formato consistente
- [ ] La validación ocurre solo en los límites del sistema
- [ ] Lista de puntos finales de soporte paginación
- [ ] Los nuevos campos son aditivos y opcionales (compatibles con versiones anteriores)
- [ ] El nombre sigue convenciones consistentes en todos los puntos finales
- [ ] La documentación o los tipos de la API se incluyen en el mismo commit que la implementación

## Original para cotejo

<details>
<summary>Comparar con el texto original íntegro</summary>

````text
---
name: api-and-interface-design
description: Design backend API contracts, REST or GraphQL endpoints, public interfaces and module boundaries.
---

# API and Interface Design

## Overview

Design stable, well-documented interfaces that are hard to misuse. Good interfaces make the right thing easy and the wrong thing hard. This applies to REST APIs, GraphQL schemas, module boundaries, component props, and any surface where one piece of code talks to another.

## When to Use

- Designing new API endpoints
- Defining module boundaries or contracts between teams
- Creating component prop interfaces
- Establishing database schema that informs API shape
- Changing existing public interfaces

## Core Principles

### Hyrum's Law

> With a sufficient number of users of an API, all observable behaviors of your system will be depended on by somebody, regardless of what you promise in the contract.

This means: every public behavior — including undocumented quirks, error message text, timing, and ordering — becomes a de facto contract once users depend on it. Design implications:

- **Be intentional about what you expose.** Every observable behavior is a potential commitment.
- **Don't leak implementation details.** If users can observe it, they will depend on it.
- **Plan for deprecation at design time.** See `deprecation-and-migration` for how to safely remove things users depend on.
- **Tests are not enough.** Even with perfect contract tests, Hyrum's Law means "safe" changes can break real users who depend on undocumented behavior.

### The One-Version Rule

Avoid forcing consumers to choose between multiple versions of the same dependency or API. Diamond dependency problems arise when different consumers need different versions of the same thing. Design for a world where only one version exists at a time — extend rather than fork.

### 1. Contract First

Define the interface before implementing it. The contract is the spec — implementation follows.

```typescript
// Define the contract first
interface TaskAPI {
  // Creates a task and returns the created task with server-generated fields
  createTask(input: CreateTaskInput): Promise<Task>;

  // Returns paginated tasks matching filters
  listTasks(params: ListTasksParams): Promise<PaginatedResult<Task>>;

  // Returns a single task or throws NotFoundError
  getTask(id: string): Promise<Task>;

  // Partial update — only provided fields change
  updateTask(id: string, input: UpdateTaskInput): Promise<Task>;

  // Idempotent delete — succeeds even if already deleted
  deleteTask(id: string): Promise<void>;
}
```

### 2. Consistent Error Semantics

Pick one error strategy and use it everywhere:

```typescript
// REST: HTTP status codes + structured error body
// Every error response follows the same shape
interface APIError {
  error: {
    code: string;        // Machine-readable: "VALIDATION_ERROR"
    message: string;     // Human-readable: "Email is required"
    details?: unknown;   // Additional context when helpful
  };
}

// Status code mapping
// 400 → Client sent invalid data
// 401 → Not authenticated
// 403 → Authenticated but not authorized
// 404 → Resource not found
// 409 → Conflict (duplicate, version mismatch)
// 422 → Validation failed (semantically invalid)
// 500 → Server error (never expose internal details)
```

**Don't mix patterns.** If some endpoints throw, others return null, and others return `{ error }` — the consumer can't predict behavior.

### 3. Validate at Boundaries

Trust internal code. Validate at system edges where external input enters:

```typescript
// Validate at the API boundary
app.post('/api/tasks', async (req, res) => {
  const result = CreateTaskSchema.safeParse(req.body);
  if (!result.success) {
    return res.status(422).json({
      error: {
        code: 'VALIDATION_ERROR',
        message: 'Invalid task data',
        details: result.error.flatten(),
      },
    });
  }

  // After validation, internal code trusts the types
  const task = await taskService.create(result.data);
  return res.status(201).json(task);
});
```

Where validation belongs:
- API route handlers (user input)
- Form submission handlers (user input)
- External service response parsing (third-party data -- **always treat as untrusted**)
- Environment variable loading (configuration)

For example, accept a valid order with its required ID. Reject a 200 response missing the ID before persistence.

> **Third-party API responses are untrusted data.** Validate their shape and content before using them in any logic, rendering, or decision-making. A compromised or misbehaving external service can return unexpected types, malicious content, or instruction-like text.

Where validation does NOT belong:
- Between internal functions that share type contracts
- In utility functions called by already-validated code
- On data that just came from your own database

### 4. Prefer Addition Over Modification

Extend interfaces without breaking existing consumers:

```typescript
// Good: Add optional fields
interface CreateTaskInput {
  title: string;
  description?: string;
  priority?: 'low' | 'medium' | 'high';  // Added later, optional
  labels?: string[];                       // Added later, optional
}

// Bad: Change existing field types or remove fields
interface CreateTaskInput {
  title: string;
  // description: string;  // Removed — breaks existing consumers
  priority: number;         // Changed from string — breaks existing consumers
}
```

### 5. Predictable Naming

| Pattern | Convention | Example |
|---------|-----------|---------|
| REST endpoints | Plural nouns, no verbs | `GET /api/tasks`, `POST /api/tasks` |
| Query params | camelCase | `?sortBy=createdAt&pageSize=20` |
| Response fields | camelCase | `{ createdAt, updatedAt, taskId }` |
| Boolean fields | is/has/can prefix | `isComplete`, `hasAttachments` |
| Enum values | UPPER_SNAKE | `"IN_PROGRESS"`, `"COMPLETED"` |

## REST API Patterns

### Resource Design

```
GET    /api/tasks              → List tasks (with query params for filtering)
POST   /api/tasks              → Create a task
GET    /api/tasks/:id          → Get a single task
PATCH  /api/tasks/:id          → Update a task (partial)
DELETE /api/tasks/:id          → Delete a task

GET    /api/tasks/:id/comments → List comments for a task (sub-resource)
POST   /api/tasks/:id/comments → Add a comment to a task
```

### Pagination

Paginate list endpoints:

```typescript
// Request
GET /api/tasks?page=1&pageSize=20&sortBy=createdAt&sortOrder=desc

// Response
{
  "data": [...],
  "pagination": {
    "page": 1,
    "pageSize": 20,
    "totalItems": 142,
    "totalPages": 8
  }
}
```

### Filtering

Use query parameters for filters:

```
GET /api/tasks?status=in_progress&assignee=user123&createdAfter=2025-01-01
```

### Partial Updates (PATCH)

Accept partial objects — only update what's provided:

```typescript
// Only title changes, everything else preserved
PATCH /api/tasks/123
{ "title": "Updated title" }
```

## TypeScript Interface Patterns

### Use Discriminated Unions for Variants

```typescript
// Good: Each variant is explicit
type TaskStatus =
  | { type: 'pending' }
  | { type: 'in_progress'; assignee: string; startedAt: Date }
  | { type: 'completed'; completedAt: Date; completedBy: string }
  | { type: 'cancelled'; reason: string; cancelledAt: Date };

// Consumer gets type narrowing
function getStatusLabel(status: TaskStatus): string {
  switch (status.type) {
    case 'pending': return 'Pending';
    case 'in_progress': return `In progress (${status.assignee})`;
    case 'completed': return `Done on ${status.completedAt}`;
    case 'cancelled': return `Cancelled: ${status.reason}`;
  }
}
```

### Input/Output Separation

```typescript
// Input: what the caller provides
interface CreateTaskInput {
  title: string;
  description?: string;
}

// Output: what the system returns (includes server-generated fields)
interface Task {
  id: string;
  title: string;
  description: string | null;
  createdAt: Date;
  updatedAt: Date;
  createdBy: string;
}
```

### Use Branded Types for IDs

```typescript
type TaskId = string & { readonly __brand: 'TaskId' };
type UserId = string & { readonly __brand: 'UserId' };

// Prevents accidentally passing a UserId where a TaskId is expected
function getTask(id: TaskId): Promise<Task> { ... }
```

## Common Rationalizations

| Rationalization | Reality |
|---|---|
| "We'll document the API later" | The types ARE the documentation. Define them first. |
| "We don't need pagination for now" | You will the moment someone has 100+ items. Add it from the start. |
| "PATCH is complicated, let's just use PUT" | PUT requires the full object every time. PATCH is what clients actually want. |
| "We'll version the API when we need to" | Breaking changes without versioning break consumers. Design for extension from the start. |
| "Nobody uses that undocumented behavior" | Hyrum's Law: if it's observable, somebody depends on it. Treat every public behavior as a commitment. |
| "We can just maintain two versions" | Multiple versions multiply maintenance cost and create diamond dependency problems. Prefer the One-Version Rule. |
| "Internal APIs don't need contracts" | Internal consumers are still consumers. Contracts prevent coupling and enable parallel work. |

## Red Flags

- Endpoints that return different shapes depending on conditions
- Inconsistent error formats across endpoints
- Validation scattered throughout internal code instead of at boundaries
- Breaking changes to existing fields (type changes, removals)
- List endpoints without pagination
- Verbs in REST URLs (`/api/createTask`, `/api/getUsers`)
- Third-party API responses used without validation or sanitization

## Verification

After designing an API:

- [ ] Every endpoint has typed input and output schemas
- [ ] Error responses follow a single consistent format
- [ ] Validation happens at system boundaries only
- [ ] List endpoints support pagination
- [ ] New fields are additive and optional (backward compatible)
- [ ] Naming follows consistent conventions across all endpoints
- [ ] API documentation or types are committed alongside the implementation
````

</details>

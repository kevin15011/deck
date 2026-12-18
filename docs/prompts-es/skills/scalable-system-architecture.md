# Arquitectura de sistemas escalables

**Cuándo usar este contenido** — Planificar cómo escalar el frontend y el backend y cómo responder ante una sobrecarga.

[Índice de instrucciones](../README.md) · [Fuente](../../../crates/host/assets/session-skills.json) · [Licencia del paquete](../../../crates/host/assets/session-skills.LICENSE)

**Entrega bajo demanda.** La habilidad se carga por su identificador.

- Clave en el catálogo — `skills[name="scalable-system-architecture"].resources["SKILL.md"].text`
- SHA-256 — `048e763709fcfe9de4f9028303af6d4d108d2d2e3375e23541b29cef8ed5821e`

## Traducción al español

> Traducción asistida por modelos locales. Para comprobar una condición o copiar un literal, consulte el original al final de la página.

**Descripción** — Planificar la escalabilidad del frontend y del backend, los límites entre servicios, la responsabilidad sobre el estado, las colas, la caché, la contrapresión y el comportamiento ante una sobrecarga.

- `name` — `scalable-system-architecture`



## Arquitectura de sistema escalable

### Sinopsis

Trazar una acción de usuario desde la intención hasta el resultado visible. Marca quién puede cambiar cada hecho, dónde la acción se vuelve duradera y qué ve la persona que llama si una dependencia se detiene. Registra la carga de trabajo que impulsa la decisión, como las ediciones simultáneas máximas, el tamaño de ráfaga o la edad del trabajo aceptado. Etiquetar pronósticos por separado de las mediciones.

### Cuándo usar

- Una característica abarca el estado UI, una operación de dominio y el trabajo en segundo plano.
- Los equipos necesitan cambiar o escalar una capacidad de forma independiente.
- Un pico de tráfico, una lectura de datos obsoletos o una dependencia lenta afecta a tareas independientes.

### Principios básicos

#### Elegir un límite alrededor de una regla de negocio

Comienza con la regla que debe seguirse después de escribir. Darle autoridad a un módulo para hacerla cumplir. Mantenga la presentación y el transporte en el borde, coordine el caso de uso en la capa de aplicación y mantenga las decisiones de dominio independientes de las bibliotecas UI, de almacenamiento y de mensajería. Utilizar la estructura existente del proyecto donde exprese esas responsabilidades.

Prefiere un monolito modular mientras que una llamada en proceso y una transacción local cumplen con los requisitos. Antes de extraer un servicio, identifique la necesidad específica de capacidad separada, cadencia de liberación o aislamiento de fallas. Nombre los datos que poseería y las llamadas que cruzarían la red. Si dos servicios propuestos deben implementarse juntos y actualizar los mismos registros, resuelva su propiedad primero.

#### Trazar el estado desde la entrada hasta la siguiente lectura

| Estado | Responsable | Decisión pendiente |
|---|---|---|
| Entrada o selección no guardada | El ámbito UI más estrecho que debe conservarlo | ¿Qué navegación, actualización o reintento debería mantener el borrador? |
| Hecho de negocio confirmado | El módulo de dominio que acepta el comando | ¿Cuándo queda guardado el resultado de forma duradera y cómo conoce el cliente la versión confirmada? |
| Vista o proyección en caché | Un lector que obtiene los datos de la fuente de referencia | ¿Cuánto desfase se admite y cómo se recupera una actualización perdida? |

Para UI optimista, realizar un seguimiento de la mutación pendiente por separado del valor confirmado. Reconciliar un rechazo o una respuesta tardía contra la solicitud o versión coincidente. Deshacer un fallo anterior debe preservar las ediciones más recientes.

#### Elige lo que puedes terminar más tarde

Ejecute de forma síncrona las tareas cuyo resultado determine el éxito del comando. Para las tareas diferidas, defina qué garantiza el estado «aceptado», cómo se observa la finalización y cuánto puede tardar. Si una escritura confirmada requiere emitir un evento, registre la intención de enviarlo en una bandeja de salida dentro de la misma transacción o use un mecanismo de transferencia atómica equivalente.

Prepare los consumidores para recibir el mismo mensaje más de una vez. Use un ID de operación estable y, cuando sea posible, confirme en una sola operación la decisión de deduplicación y el efecto. Para efectos externos, use el mecanismo de idempotencia del destinatario o aclare cualquier resultado incierto antes de reintentar. Confirme la recepción solo después de guardar el progreso de forma duradera. Exija un orden únicamente dentro de la entidad o del flujo cuya regla dependa de él.

#### Limite el trabajo según la capacidad de la dependencia más lenta

Fije un plazo de extremo a extremo y asigne una parte a las llamadas a otros servicios. Limite la concurrencia y el trabajo en cola en el recurso que restringe la capacidad. Decida qué respuesta recibirá el solicitante cuando se agote la capacidad y cómo se procesará el trabajo aceptado tras la recuperación. Coordine los reintentos en una sola capa, con un límite, esperas progresivas y variación aleatoria. Aísle los trabajos que fallan reiteradamente para que los demás puedan continuar.

Guarde en caché una lectura cuyo coste elevado haya medido si el producto admite un período definido de desactualización. Incluya en la clave de caché el cliente, el ámbito de permisos y los parámetros de consulta que afecten al resultado. Elija entre invalidación y caducidad, y prevea el caso en que varias solicitudes simultáneas no encuentren los datos en caché. Si falla la caché y todas las solicitudes llegan a la misma base de datos, pueden saturarla aunque funcione correctamente.

### Ejemplo trabajado

La pantalla de exportación puede mostrar «en cola» una vez que se hayan guardado de forma duradera la solicitud y la intención de enviarla. Muestra «lista» cuando el proceso de trabajo publica el resultado. Si el proceso se detiene después de publicarlo pero antes de confirmar la recepción, el reintento usa el mismo ID de exportación y reconoce el resultado existente. Un pico de demanda aumenta el tiempo de espera de las exportaciones en cola. Limite los procesos simultáneos a la capacidad disponible para exportaciones para que las lecturas interactivas puedan completarse.

### Señales de alerta

- Dos módulos escriben el mismo hecho de negocio o el cliente considera que dos almacenes de datos son la fuente de referencia.
- Cada servicio reintenta de forma independiente y un único tiempo de espera multiplica las solicitudes posteriores.
- La interfaz indica que una tarea terminó al ponerla en cola o informa de un fallo al vencer el plazo de espera cuando el resultado aún se desconoce.
- Al añadir procesos de trabajo aumentan las esperas por bloqueos o las restricciones de tráfico en los servicios dependientes sin que aumente la tasa de procesamiento.

### Verificación

Seleccione las comprobaciones para el límite que cambió.

- [ ] Trazar un comando representativo a través de su escritura autorizada y volver a la UI, incluyendo el rechazo o una respuesta tardía.
- [ ] Detenga a un consumidor después de producir el efecto y antes de confirmar la recepción. Compruebe que la nueva entrega del mensaje conserva el resultado prometido.
- [ ] Ralentice una dependencia con una carga representativa. Observe los límites del trabajo en curso, la respuesta que recibe el solicitante ante la sobrecarga y cómo se reduce el trabajo acumulado tras la recuperación.
- [ ] Siga una operación mediante su ID de correlación en los registros de solicitudes y trabajos. Compare con los objetivos del flujo la latencia percibida por el usuario, la tasa de errores, la saturación de las dependencias y la antigüedad del trabajo más antiguo en cola.
- [ ] Si cambia la caché, pruebe una consulta con la caché vacía y una lectura posterior a una escritura. Confirme que se respetan las garantías de actualización y el ámbito de acceso.

## Original para cotejo

<details>
<summary>Comparar con el texto original íntegro</summary>

```text
---
name: scalable-system-architecture
description: Plan frontend and backend scalability, service boundaries, state ownership, queues, caching, backpressure and overload behavior.
---

# Scalable System Architecture

## Overview

Trace one user action from intent to visible result. Mark who can change each fact, where the action becomes durable, and what the caller sees if a dependency stalls. Record the workload that drives the decision, such as peak concurrent edits, burst size, or accepted job age. Label forecasts separately from measurements.

## When to Use

- A feature spans UI state, a domain operation, and background work.
- Teams need to change or scale one capability independently.
- A traffic spike, stale read, or slow dependency affects unrelated work.

## Core Principles

### Choose a boundary around a business rule

Start with the rule that must hold after a write. Give one module authority to enforce it. Keep presentation and transport at the edge, coordinate the use case in the application layer, and keep domain decisions independent of UI, storage, and messaging libraries. Use the project's existing structure wherever it expresses those responsibilities.

Prefer a modular monolith while an in-process call and a local transaction meet the requirements. Before extracting a service, identify the specific need for separate capacity, release cadence, or fault isolation. Name the data it would own and the calls that would cross the network. If two proposed services must deploy together and update the same records, resolve their ownership first.

### Trace state from input to the next read

| State | Owner | Decision to make |
|---|---|---|
| Unsaved input or selection | The narrowest UI scope that must preserve it | Which navigation, refresh, or retry should keep the draft? |
| Committed business fact | The domain module that accepts the command | When is success durable, and how does a client learn the committed version? |
| Cached view or projection | A reader deriving data from the authoritative fact | How stale may it be, and how does it catch up after a missed update? |

For optimistic UI, track the pending mutation separately from the confirmed value. Reconcile a rejection or a late response against the matching request or version. Undoing an older failure must preserve newer edits.

### Choose what can finish later

Keep work synchronous when its result decides whether the command succeeds. For deferred work, define what “accepted” promises, how completion is observed, and how long it may take. When a committed write requires an event, record the intent in the same transaction using an outbox or use an equivalent atomic handoff.

Design consumers for redelivery. Use a stable operation ID and commit the deduplication decision with the effect where possible. For an external effect, use the recipient's idempotency facility or reconcile an uncertain outcome before retrying. Acknowledge after durable progress. Require ordering only within the entity or stream whose rule depends on it.

### Bound work at the slowest dependency

Set an end-to-end deadline and give downstream calls a share of it. Bound concurrency and queued work at the constrained resource. Decide what the caller sees when capacity runs out and how accepted work drains after recovery. Coordinate retries at one layer with a finite budget, backoff, and jitter. Isolate repeatedly failing jobs so healthy work can proceed.

Cache a measured expensive read when the product permits a defined staleness window. Include the tenant, permission scope, and query inputs that affect the result in the cache key. Choose invalidation or expiry, then account for simultaneous misses. A cache outage that sends every caller to the same database can exhaust a healthy origin.

## Worked Example

An export screen can show “queued” once the export request and its dispatch intent are durable. It shows “ready” once the worker publishes the result. If the worker stops after publishing but before acknowledging, the retry uses the same export ID and recognizes the existing result. A surge increases the age of waiting exports. Limit concurrent workers to the capacity available for exports so interactive reads can still finish.

## Red Flags

- Two modules write the same business fact or the client treats two stores as authoritative.
- Each service retries independently and a single timeout multiplies downstream requests.
- The UI reports completion at enqueue time, or reports failure after a timeout with an unknown outcome.
- Adding workers increases lock waits or downstream throttling while throughput stays flat.

## Verification

Choose checks for the boundary that changed.

- [ ] Trace a representative command through its authoritative write and back to the UI, including rejection or a late response.
- [ ] Stop a consumer after its effect and before acknowledgement. Redelivery preserves the promised outcome.
- [ ] Slow one dependency under representative load. Observe bounded in-flight work, the caller's overload response, and backlog recovery.
- [ ] Follow one operation across request and job logs by correlation ID. Compare user-visible latency, error rate, dependency saturation, and age of the oldest queued job with the workflow's objectives.
- [ ] For a cache change, exercise a cold miss and a read after a write. Confirm the promised freshness and access scope.
```

</details>

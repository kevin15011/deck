# Diseño y optimización de bases de datos

**Cuándo usar este contenido** — Modelar datos relacionales o NoSQL y optimizar las consultas.

[Índice de instrucciones](../README.md) · [Fuente](../../../crates/host/assets/session-skills.json) · [Licencia del paquete](../../../crates/host/assets/session-skills.LICENSE)

**Entrega bajo demanda.** La habilidad se carga por su identificador.

- Clave en el catálogo — `skills[name="database-design-and-optimization"].resources["SKILL.md"].text`
- SHA-256 — `6e7f8138f328d56ec9f2d34d53a57a21555ab892c81476beb364487239a66485`

## Traducción al español

> Traducción asistida por modelos locales. Para comprobar una condición o copiar un literal, consulte el original al final de la página.

**Descripción** — Guías de modelado de datos relacionales y NoSQL y optimización de consultas.  Úselo al elegir esquemas, claves, índices, paginación o límites de transacciones, diagnosticar lecturas costosas o migrar datos en vivo de forma segura.

- `name` — `database-design-and-optimization`



## Diseño y optimización de bases de datos

### Sinopsis

Parta de una regla de negocio que siempre deba cumplirse y de un patrón de acceso representativo. Para una lectura, registre los filtros, el orden, el tamaño esperado del resultado y la frecuencia. Para una escritura, identifique qué datos deben cambiar juntos y qué escritura concurrente podría invalidar la decisión.

### Cuándo usar

- Una nueva relación, documento o clave de partición cambia la forma en que se leen y escriben los datos.
- Una lista se ralentiza con la profundidad, una solicitud emite una búsqueda por resultado o un índice agrega costo de escritura.
- Hay conflictos entre actualizaciones simultáneas o un cambio de esquema debe admitir versiones antiguas y nuevas de la aplicación.

### Principios básicos

#### Propiedad, cardinalidad y crecimiento del modelo

En un modelo relacional, asigne una clave estable a cada hecho. Exprese las relaciones obligatorias, la unicidad y los valores válidos mediante restricciones que la base de datos pueda imponer. Normalice los hechos que se actualizan de forma independiente. Si el modelo de lectura está desnormalizado, indique quién tiene autoridad para escribir, cuánto retraso se admite y cómo reconstruir el modelo.

En una base de datos documental, incluya los documentos hijos dentro del padre si su número está acotado, comparten el ciclo de vida del padre y deben cambiar de forma atómica con él. Use referencias para los hijos que se actualizan de forma independiente o cuyo número no tiene límite. Si los datos se particionan, evalúe la clave teniendo en cuenta tanto el volumen total como el cliente o intervalo de mayor actividad. Incluso con muchas claves distintas, una partición puede concentrar una carga excesiva.

#### Lea el plan antes de elegir un índice

Registre la estructura real de la consulta, los parámetros habituales y un caso con distribución sesgada. Obtenga un plan estimado con `EXPLAIN` o su equivalente en el motor usado. Antes de recoger estadísticas reales de ejecución, elija un entorno seguro y representativo. Algunos modos de análisis ejecutan la sentencia, incluidas las escrituras.

Compare las filas o documentos examinados con los devueltos. Revise los errores de estimación, las ordenaciones, los bucles de unión y las particiones consultadas. Un recorrido completo puede ser eficiente si la consulta devuelve gran parte de una tabla. Para consultas selectivas, proponga un índice a partir de las condiciones de igualdad, el rango y el orden solicitado. Verifique qué prefijo y qué orden usa el motor. Compare la latencia y el trabajo realizado con los mismos datos de entrada. Tenga en cuenta el espacio que ocupa el índice y la amplificación de escrituras.

#### Limite las lecturas de listas

En un entorno multiusuario, una consulta para un cliente con mucha actividad podría examinar 50.000 filas y devolver 200 tras aplicar los filtros. Compare la estimación de salida con esas 200 e informe por separado de las 50.000 examinadas.

Para consultar los pedidos más recientes de un cliente, ordene por fecha de creación y use un ID de pedido único para desempatar. Un índice compuesto adecuado puede servir tanto para filtrar por cliente como para ordenar. Un cursor de paginación por clave contiene ambos valores de ordenación y reanuda la consulta estrictamente después de esa tupla en la dirección solicitada. Vincúlelo al mismo cliente, filtros y orden. Defina si, cuando cambian los datos entre páginas, se muestra una lista actualizada o una instantánea estable.

Compare el número de consultas a la base de datos con dos tamaños de página de registros padre. Una consulta de hijos por cada padre indica un problema N+1. Obtenga primero la página de padres y consulte por lotes las claves relacionadas, o use una unión que respete los límites de esa página. Compruebe si hay padres duplicados, transferencias excesivas de filas o colecciones de hijos sin límite. Paralelizar las consultas sigue consumiendo una solicitud por padre.

#### Preserve la invariante ante escrituras concurrentes

Al reservar existencias, la secuencia «leer la cantidad disponible, restar y guardar» permite que dos operaciones reserven la última unidad. Si hay un único registro de existencias, actualícelo solo si quedan suficientes unidades y compruebe si la escritura tuvo éxito. Si la invariante abarca varios registros, elija un nivel de aislamiento o un bloqueo que proteja toda la condición. Según la invariante, use una restricción, una comprobación de versión o un bloqueo del alcance adecuado. Verifique qué garantías de atomicidad ofrece la base de datos entre registros o particiones.

Mantenga las transacciones cortas, adquiera recursos compartidos en un orden consistente y mueva las llamadas de red fuera del bloqueo. Vuelva a intentar toda la transacción en un conflicto reintentable con un presupuesto limitado. Si se pierde un acuse de recibo de confirmación, resuelva el resultado mediante el ID de la operación antes de repetir una escritura no idempotente.

### Migraciones en vivo y recuperación

1. **Ampliación.** Añada una representación compatible. Con datos representativos, compruebe cómo gestiona el motor los bloqueos, las reescrituras, la creación de índices y la replicación. Defina cuándo pausar según los límites de latencia, espera por bloqueos y retraso de replicación del servicio. Si la reescritura bloquearía el servicio más allá de esos límites, opte por una copia por etapas seguida del cambio a la nueva representación o informe de la interrupción necesaria.
2. **Compatibilidad de las escrituras.** Mientras coexistan varias versiones, asegúrese de que las versiones compatibles puedan leer las nuevas escrituras. Tenga en cuenta los procesos antiguos que solo actualizan la representación anterior. Mantenga una fuente de referencia y un mecanismo para conciliar cambios durante la transición.
3. **Migración de datos existentes y cambio de lectura.** Copie los datos en lotes acotados y reanudables. Use versiones o escrituras condicionales para impedir que un lote antiguo sobrescriba una edición posterior. Compare valores e invariantes de negocio, incluidas las escrituras realizadas durante la copia. Dos conjuntos con igual número de filas pueden contener valores obsoletos o mal asignados. Cambie las lecturas a la nueva representación una vez confirmada la paridad.
4. **Retirada y recuperación.** Retire la representación anterior solo cuando ya no queden procesos antiguos de lectura o escritura y haya concluido el plazo de reversión. Identifique el último paso reversible. Antes de realizar cambios destructivos, ensaye la restauración de una copia de seguridad en un destino aislado y verifique cómo se conservarán o conciliarán las escrituras posteriores al punto de recuperación.

### Señales de alerta

- Una propuesta de índice no tiene un plan de consulta correspondiente, o cada campo obtiene un índice de forma predeterminada.
- Un cursor de página contiene solo una marca de tiempo no única.
- La migración se valida en una base de datos vacía o el script de reversión elimina datos escritos por la nueva versión.

### Verificación

Seleccione la evidencia para la operación afectada.

- [ ] Compare los planes de consulta representativos antes y después del cambio, el trabajo realizado y la latencia con un volumen y una distribución sesgada de datos realistas.
- [ ] Pruebe la paginación con valores empatados y un cambio concurrente. Verifique que los resultados respeten el comportamiento prometido de lista actualizada o instantánea y que las lecturas relacionadas sigan acotadas.
- [ ] Intercale dos escrituras en conflicto. Verifique la invariante de negocio y el resultado que recibe cada solicitante.
- [ ] Interrumpa y reanude la copia de datos mientras escriben tanto la versión antigua como la nueva. Verifique la paridad y la compatibilidad en los puntos de cambio y de reversión.
- [ ] Para migraciones destructivas, verifique los datos restaurados contra invariantes de la aplicación y el punto de recuperación y el tiempo de recuperación requeridos.

## Original para cotejo

<details>
<summary>Comparar con el texto original íntegro</summary>

```text
---
name: database-design-and-optimization
description: Guides relational and NoSQL data modeling and query optimization. Use when choosing schemas, keys, indexes, pagination, or transaction boundaries, diagnosing expensive reads, or migrating live data safely.
---

# Database Design and Optimization

## Overview

Start with a business invariant and a representative access pattern. For a read, record its filters, ordering, expected result size, and frequency. For a write, identify what must change together and which concurrent writer could invalidate the decision.

## When to Use

- A new relationship, document, or partition key changes how data is read and written.
- A list slows down with depth, a request issues one lookup per result, or an index adds write cost.
- Concurrent updates conflict or a schema change must support old and new application versions.

## Core Principles

### Model ownership, cardinality, and growth

In a relational model, give each fact a stable key. Express required relationships, uniqueness, and valid values with constraints the store can enforce. Normalize independently updated facts. For a denormalized read model, name the authoritative writer, acceptable lag, and how to rebuild it.

In a document store, embed bounded children that share a lifecycle and must change atomically with the parent. Reference independently updated or unbounded children. In a partitioned store, evaluate the key against the busiest tenant or time range as well as total volume. A high count of distinct keys can still hide one hot partition.

### Read the plan before choosing an index

Capture the actual query shape, typical parameters, and a skewed case. Use an estimated plan such as `EXPLAIN` or the store's equivalent. For actual execution statistics, choose a safe representative environment first. Some analyze modes execute the statement, including its writes.

Inspect rows or documents examined versus returned, estimate errors, sorts, join loops, and partitions contacted. A scan can be efficient when a query returns much of a table. For a selective query, derive a candidate index from the equality predicates, range, and requested order. Verify which prefix and ordering the engine uses. Compare latency and work on the same input and account for index storage and write amplification.

### Bound list reads

For a busy tenant, a scan might examine 50,000 rows and emit 200 after filtering. Compare the estimated output to those 200 and report the 50,000 examined separately.

For “newest orders for one tenant,” order by creation time and a unique order ID to break ties. A matching composite index can support the tenant filter and this order. A keyset cursor carries both ordering values and resumes strictly after that tuple in the requested direction. Bind it to the same tenant, filters, and ordering. Define whether callers see a live list or a stable snapshot when records change between pages.

For a page of parents, compare the number of store requests at two page sizes. One child lookup per parent indicates N+1. Fetch the parent page first, then batch related keys or use a join that preserves the parent page boundary. Check for duplicate parents, excessive rows transferred, and unbounded child collections. Parallel lookups still consume one request per parent.

### Protect the invariant under concurrency

For a stock reservation, “read available, subtract, save” allows two writers to spend the last unit. For a single stock record, update only if enough units remain and check whether the write succeeded. For an invariant spanning several records, choose transaction isolation or locking that protects the entire predicate. Choose a constraint, version check, or appropriately scoped lock for the actual invariant. Verify the store's atomicity scope for operations spanning records or partitions.

Keep transactions short, acquire shared resources in a consistent order, and move network calls outside the lock. Retry the whole transaction on a retryable conflict with a bounded budget. If a commit acknowledgement is lost, resolve the outcome by operation ID before repeating a non-idempotent write.

## Live Migrations and Recovery

1. **Expand.** Add a compatible representation. Check the engine's actual lock, rewrite, index-build, and replication behavior on representative data. Set pause criteria from the service's latency, lock-wait, and lag budgets. If the engine requires a blocking rewrite beyond those limits, choose a staged copy and cutover or surface the downtime requirement.
2. **Keep writes compatible.** While versions coexist, make new writes readable by supported versions. Account for old writers that update only the old representation. Retain a source of truth and a way to reconcile changes during the transition.
3. **Backfill and switch.** Copy in bounded, resumable batches. Use a version or conditional write so an old batch cannot overwrite a newer edit. Compare values and business invariants, including writes made during the backfill. Equal row counts can hide stale or misassigned values. Switch readers after parity holds.
4. **Contract and recover.** Retire the old representation after old readers, writers, and the rollback window have cleared. Identify the last reversible step. Before destructive changes, rehearse restoring a backup to an isolated target and verify how writes since the recovery point will be retained or reconciled.

## Red Flags

- An index proposal has no corresponding query plan, or every field gets an index by default.
- A page cursor contains only a nonunique timestamp.
- A migration passes on an empty database, or a rollback script drops data written by the new version.

## Verification

Select evidence for the affected operation.

- [ ] Compare representative before/after plans, work examined, and latency with realistic volume and skew.
- [ ] Page across tied values and a concurrent change. Check results against the promised live or snapshot semantics and confirm related reads stay bounded.
- [ ] Interleave two conflicting writers. Verify the business invariant and the result each caller receives.
- [ ] Interrupt and resume a backfill while old and new versions write. Verify parity and compatibility at the cutover and rollback points.
- [ ] For destructive migrations, verify restored data against application invariants and the required recovery point and recovery time.
```

</details>

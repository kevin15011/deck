# Retirada y migración de sistemas

**Cuándo usar este contenido** — Planificar la sustitución de sistemas, API o funciones antiguas.

[Índice de instrucciones](../README.md) · [Fuente](../../../crates/host/assets/session-skills.json) · [Licencia del paquete](../../../crates/host/assets/session-skills.LICENSE)

**Entrega bajo demanda.** La habilidad se carga por su identificador.

- Clave en el catálogo — `skills[name="deprecation-and-migration"].resources["SKILL.md"].text`
- SHA-256 — `a2b696c8ef6273d57b4d7eae645f9b3950af4f3abe57823987c68cadee9471b1`

## Traducción al español

> Traducción asistida por modelos locales. Para comprobar una condición o copiar un literal, consulte el original al final de la página.

**Descripción** — Gestiona la desaprobación y la migración.  Úselo al quitar sistemas, API o características antiguos.  Úselo al migrar usuarios de una implementación a otra.  Úselo al decidir si mantener o poner el código existente.

- `name` — `deprecation-and-migration`



## Deprecación y migración

### Sinopsis

El código es un pasivo, no un activo. Cada línea de código tiene un costo de mantenimiento continuo — bugs a corregir, dependencias a actualizar, parches de seguridad a aplicar y nuevos ingenieros a bordo. La desaprobación es la disciplina de eliminar el código que ya no se gana su mantenimiento, y la migración es el proceso de mover a los usuarios de forma segura de lo viejo a lo nuevo.

La mayoría de las organizaciones de ingeniería son buenas para construir cosas. Pocos son buenos para eliminarlos. Esta habilidad aborda esa brecha.

### Cuándo usar

- Reemplazar un sistema antiguo, API, o biblioteca con uno nuevo
- Puesta del sol una característica que ya no es necesaria
- Consolidación de implementaciones duplicadas
- Eliminar código muerto que nadie posee, pero que todo el mundo depende de él
- Planificación del ciclo de vida de un nuevo sistema (la planificación de desaprobación comienza en el momento del diseño)
- Decidir si mantener un sistema heredado o invertir en migración

### Principios básicos

#### El código es una responsabilidad

Cada línea de código tiene un costo continuo: necesita pruebas, documentación, parches de seguridad, actualizaciones de dependencias y sobrecarga mental para cualquier persona que trabaje cerca. El valor del código es la funcionalidad que proporciona, no el código en sí. Cuando la misma funcionalidad puede proporcionarse con menos código, menos complejidad o mejores abstracciones — El viejo código debe ir.

#### La ley de Hyrum hace difícil la eliminación

Con suficientes usuarios, cada comportamiento observable depende de — incluyendo errores, peculiaridades de tiempo y efectos secundarios indocumentados. Esta es la razón por la cual la desaprobación requiere una migración activa, no solo un anuncio. Los usuarios no pueden "cambiar" cuando dependen de comportamientos que el reemplazo no replica.

#### La planificación de desprestigio comienza en el momento del diseño

Cuando construya algo nuevo, pregunte: "¿Cómo eliminaríamos esto en 3 años?" Los sistemas diseñados con interfaces limpias, indicadores de características y área de superficie mínima son más fáciles de desaprobar que los sistemas que filtran detalles de implementación en todas partes.

### La decisión de desaprobación

Antes de desaprobar cualquier cosa, responda estas preguntas:

```
1. ¿Este sistema sigue proporcionando un valor único?
   → Si es así, mantenlo. Si no, proceda.

2. ¿Cuántos users/consumers dependen de ello?
   → Cuantificar el alcance de la migración.

3. ¿Existe un sustituto?
   → Si no, construye primero el reemplazo. No te desprecies sin una alternativa.

4. ¿Cuál es el costo de migración para cada consumidor?
   → Si es trivialmente automatizado, hazlo. Si es manual y de alto esfuerzo, pesa contra el costo de mantenimiento.

5. ¿Cuál es el costo de mantenimiento continuo de NO desaprobar?
   → Riesgo de seguridad, tiempo de ingeniería, costo de oportunidad de complejidad.
```

### Obligatorio vs. Deprecación Asesora

| Tipo | Cuándo usar | Mecanismo |
|------|-------------|-----------|
| **Asesoramiento** | La migración es opcional, el sistema antiguo es estable | Advertencias, documentación, empujones. Los usuarios migran en su propia línea de tiempo. |
| **Obligatorio** | El sistema antiguo tiene problemas de seguridad, bloquea el progreso o el costo de mantenimiento es insostenible. | Plazo difícil. El sistema antiguo será eliminado por la fecha X. Proporcionar herramientas de migración. |

**Por defecto, de asesoramiento.** Usar obligatoriamente solo cuando el costo o riesgo de mantenimiento justifique forzar la migración. La depreciación obligatoria requiere proporcionar herramientas de migración, documentación y soporte — No puedes simplemente anunciar una fecha límite.

### El proceso de migración

#### Paso 1: Construir el reemplazo

No desprecies sin una alternativa de trabajo. El sustituto deberá:

- Cubrir todos los casos críticos de uso del sistema antiguo
- Tener documentación y guías de migración
- Ser probado en la producción (no solo "teóricamente mejor")

#### Paso 2: Anuncio y Documento

Para las rutas HTTP, registre por separado el anuncio, la fecha efectiva de obsolescencia (`Deprecation`) y la fecha prevista de retirada (`Sunset`). Mantenga el servicio para los clientes actuales. El aviso por sí solo nunca autoriza la retirada. Antes, confirme que la migración terminó, que el uso es cero y que tiene autorización para retirar la ruta.

```markdown
## Aviso de Despreciación: OldService

**Estado:** Desaprobado a partir de 2025-03-01
**Reemplazo:** NewService (ver guía de migración a continuación)
**Fecha de eliminación:** Asesoramiento — No hay fecha límite difícil todavía
**Motivo:** OldService requiere escalado manual y carece de observabilidad.
            NewService maneja ambos automáticamente.

### Guía de migración
1. Reemplazar `import { client } from 'old-service'` con `import { client } from 'new-service'`
2. Configuración de actualización (ver ejemplos a continuación)
3. Ejecute el script de verificación de migración: `npx migrate-check`
```

#### Paso 3 : Migrar incrementalmente

Migrar a los consumidores de uno en uno, no todos a la vez. Para cada consumidor:

```
1. Identificar todos los puntos de contacto con el sistema obsoleto
2. Actualización para usar el reemplazo
3. Verificar coincidencias de comportamiento (pruebas, comprobaciones de integración)
4. Eliminar referencias al antiguo sistema
5. Confirmar que no hay regresiones
```

**La regla Churn:** Si eres el propietario de la infraestructura que está en desuso, eres responsable de migrar a tus usuarios. — o proporcionar actualizaciones compatibles con versiones anteriores que no requieren migración. No anuncies desaprobación y deja que los usuarios lo descubran.

#### Paso 4 : Retire el sistema antiguo

Solo después de que todos los consumidores hayan migrado:

```
1. Verificar el uso activo cero (métricas, registros, análisis de dependencias)
2. Eliminar el código
3. Eliminar pruebas, documentación y configuración asociadas
4. Eliminar los avisos de desaprobación
5. Celebrar — Eliminar código es un logro
```

### Patrones de migración

#### Patrón estrangulador

Ejecutar sistemas viejos y nuevos en paralelo. Enruta el tráfico de forma incremental de antiguo a nuevo. Cuando el sistema antiguo maneje 0% de tráfico, elimínelo.

```
Fase 1: Nuevo sistema maneja 0%, mangos viejos 100%
Fase 2: Nuevo sistema de manipulaciones 10% (canario)
Fase 3: Nuevo sistema de manijas 50%
Fase 4: El nuevo sistema maneja 100%, el viejo sistema inactivo
Fase 5: Eliminar sistema antiguo
```

#### Patrón de adaptador

Cree un adaptador que traduzca las llamadas desde la interfaz antigua a la nueva implementación. Los consumidores siguen usando la interfaz antigua mientras migran el backend.

```typescript
// Adapter: old interface, new implementation
class LegacyTaskService implements OldTaskAPI {
  constructor(private newService: NewTaskService) {}

  // Old method signature, delegates to new implementation
  getTask(id: number): OldTask {
    const task = this.newService.findById(String(id));
    return this.toOldFormat(task);
  }
}
```

#### Migración de bandera de característica

Utilice indicadores de características para cambiar de un sistema antiguo a uno nuevo:

```typescript
function getTaskService(userId: string): TaskService {
  if (featureFlags.isEnabled('new-task-service', { userId })) {
    return new NewTaskService();
  }
  return new LegacyTaskService();
}
```

### Código zombie

El código zombi es un código que nadie posee, pero de quien todo el mundo depende. No se mantiene activamente, no tiene un propietario claro y acumula vulnerabilidades de seguridad y problemas de compatibilidad. Señales:

- No ha habido commits en 6 meses o más, pero todavía hay consumidores activos
- No hay mantenedor asignado o equipo
- Fallas de pruebas que nadie corrige
- Dependencias con vulnerabilidades conocidas que nadie actualiza
- Documentación que hace referencia a sistemas que ya no existen

**Respuesta:** Asignar un propietario y mantenerlo correctamente, o desaprobarlo con un plan de migración concreto. El código zombi no puede permanecer en el limbo — O se obtiene inversión o remoción.

### Justificaciones habituales

| Racionalización | Realidad |
|---|---|
| "Todavía funciona, ¿por qué eliminarlo?" | El código de trabajo que nadie mantiene acumula deuda de seguridad y complejidad. El costo de mantenimiento crece silenciosamente. |
| "Alguien podría necesitarlo más tarde" | Si es necesario más tarde, puede ser reconstruido. Mantener el código no utilizado "por si acaso" cuesta más que reconstruir. |
| "La migración es demasiado cara" | Compare el costo de migración con el costo de mantenimiento continuo durante 2 -3 años. La migración suele ser más barata a largo plazo. |
| "Lo vamos a desaprobar después de terminar el nuevo sistema" | La planificación de la degradación comienza en el momento del diseño. Para cuando el nuevo sistema esté listo, tendrás nuevas prioridades. Planee ahora. |
| "Los usuarios migrarán por su cuenta" | No lo harán. Proporcionar herramientas, documentación e incentivos — o hacer la migración usted mismo (la Regla Churn). |
| "Podemos mantener ambos sistemas indefinidamente" | Dos sistemas que hacen lo mismo es el doble de mantenimiento, pruebas, documentación y costos de incorporación. |

### Señales de alerta

- Sistemas obsoletos sin reemplazo disponible
- Anuncios de desuso sin herramientas de migración ni documentación
- Desvalorización "suave" que ha sido asesora durante años sin progreso
- Código zombi sin dueño y consumidores activos
- Nuevas características agregadas a un sistema obsoleto (invierta en el reemplazo en su lugar)
- Desvalorización sin medir el uso actual
- Eliminar código sin verificar cero consumidores activos

### Verificación

Después de completar una deprecación:

- [ ] El reemplazo está probado en producción y cubre todos los casos de uso críticos
- [ ] Guía de migración con pasos y ejemplos concretos
- [ ] Todos los consumidores activos han migrado (verificado por metrics/logs)
- [ ] El código antiguo, las pruebas, la documentación y la configuración se eliminan por completo
- [ ] No hay referencias al sistema obsoleto en el código base
- [ ] Se eliminan las notificaciones de desvalorización (cumplen su propósito).

## Original para cotejo

<details>
<summary>Comparar con el texto original íntegro</summary>

````text
---
name: deprecation-and-migration
description: Manages deprecation and migration. Use when removing old systems, APIs, or features. Use when migrating users from one implementation to another. Use when deciding whether to maintain or sunset existing code.
---

# Deprecation and Migration

## Overview

Code is a liability, not an asset. Every line of code has ongoing maintenance cost — bugs to fix, dependencies to update, security patches to apply, and new engineers to onboard. Deprecation is the discipline of removing code that no longer earns its keep, and migration is the process of moving users safely from the old to the new.

Most engineering organizations are good at building things. Few are good at removing them. This skill addresses that gap.

## When to Use

- Replacing an old system, API, or library with a new one
- Sunsetting a feature that's no longer needed
- Consolidating duplicate implementations
- Removing dead code that nobody owns but everybody depends on
- Planning the lifecycle of a new system (deprecation planning starts at design time)
- Deciding whether to maintain a legacy system or invest in migration

## Core Principles

### Code Is a Liability

Every line of code has ongoing cost: it needs tests, documentation, security patches, dependency updates, and mental overhead for anyone working nearby. The value of code is the functionality it provides, not the code itself. When the same functionality can be provided with less code, less complexity, or better abstractions — the old code should go.

### Hyrum's Law Makes Removal Hard

With enough users, every observable behavior becomes depended on — including bugs, timing quirks, and undocumented side effects. This is why deprecation requires active migration, not just announcement. Users can't "just switch" when they depend on behaviors the replacement doesn't replicate.

### Deprecation Planning Starts at Design Time

When building something new, ask: "How would we remove this in 3 years?" Systems designed with clean interfaces, feature flags, and minimal surface area are easier to deprecate than systems that leak implementation details everywhere.

## The Deprecation Decision

Before deprecating anything, answer these questions:

```
1. Does this system still provide unique value?
   → If yes, maintain it. If no, proceed.

2. How many users/consumers depend on it?
   → Quantify the migration scope.

3. Does a replacement exist?
   → If no, build the replacement first. Don't deprecate without an alternative.

4. What's the migration cost for each consumer?
   → If trivially automated, do it. If manual and high-effort, weigh against maintenance cost.

5. What's the ongoing maintenance cost of NOT deprecating?
   → Security risk, engineer time, opportunity cost of complexity.
```

## Compulsory vs Advisory Deprecation

| Type | When to Use | Mechanism |
|------|-------------|-----------|
| **Advisory** | Migration is optional, old system is stable | Warnings, documentation, nudges. Users migrate on their own timeline. |
| **Compulsory** | Old system has security issues, blocks progress, or maintenance cost is unsustainable | Hard deadline. Old system will be removed by date X. Provide migration tooling. |

**Default to advisory.** Use compulsory only when the maintenance cost or risk justifies forcing migration. Compulsory deprecation requires providing migration tooling, documentation, and support — you can't just announce a deadline.

## The Migration Process

### Step 1: Build the Replacement

Don't deprecate without a working alternative. The replacement must:

- Cover all critical use cases of the old system
- Have documentation and migration guides
- Be proven in production (not just "theoretically better")

### Step 2: Announce and Document

For HTTP routes, record the announcement, effective deprecation (`Deprecation`)
and planned shutdown (`Sunset`) separately. Continue serving existing clients.
A notice alone never authorizes shutdown. Confirm migration, zero usage and
removal authority first.

```markdown
## Deprecation Notice: OldService

**Status:** Deprecated as of 2025-03-01
**Replacement:** NewService (see migration guide below)
**Removal date:** Advisory — no hard deadline yet
**Reason:** OldService requires manual scaling and lacks observability.
            NewService handles both automatically.

### Migration Guide
1. Replace `import { client } from 'old-service'` with `import { client } from 'new-service'`
2. Update configuration (see examples below)
3. Run the migration verification script: `npx migrate-check`
```

### Step 3: Migrate Incrementally

Migrate consumers one at a time, not all at once. For each consumer:

```
1. Identify all touchpoints with the deprecated system
2. Update to use the replacement
3. Verify behavior matches (tests, integration checks)
4. Remove references to the old system
5. Confirm no regressions
```

**The Churn Rule:** If you own the infrastructure being deprecated, you are responsible for migrating your users — or providing backward-compatible updates that require no migration. Don't announce deprecation and leave users to figure it out.

### Step 4: Remove the Old System

Only after all consumers have migrated:

```
1. Verify zero active usage (metrics, logs, dependency analysis)
2. Remove the code
3. Remove associated tests, documentation, and configuration
4. Remove the deprecation notices
5. Celebrate — removing code is an achievement
```

## Migration Patterns

### Strangler Pattern

Run old and new systems in parallel. Route traffic incrementally from old to new. When the old system handles 0% of traffic, remove it.

```
Phase 1: New system handles 0%, old handles 100%
Phase 2: New system handles 10% (canary)
Phase 3: New system handles 50%
Phase 4: New system handles 100%, old system idle
Phase 5: Remove old system
```

### Adapter Pattern

Create an adapter that translates calls from the old interface to the new implementation. Consumers keep using the old interface while you migrate the backend.

```typescript
// Adapter: old interface, new implementation
class LegacyTaskService implements OldTaskAPI {
  constructor(private newService: NewTaskService) {}

  // Old method signature, delegates to new implementation
  getTask(id: number): OldTask {
    const task = this.newService.findById(String(id));
    return this.toOldFormat(task);
  }
}
```

### Feature Flag Migration

Use feature flags to switch consumers from old to new system one at a time:

```typescript
function getTaskService(userId: string): TaskService {
  if (featureFlags.isEnabled('new-task-service', { userId })) {
    return new NewTaskService();
  }
  return new LegacyTaskService();
}
```

## Zombie Code

Zombie code is code that nobody owns but everybody depends on. It's not actively maintained, has no clear owner, and accumulates security vulnerabilities and compatibility issues. Signs:

- No commits in 6+ months but active consumers exist
- No assigned maintainer or team
- Failing tests that nobody fixes
- Dependencies with known vulnerabilities that nobody updates
- Documentation that references systems that no longer exist

**Response:** Either assign an owner and maintain it properly, or deprecate it with a concrete migration plan. Zombie code cannot stay in limbo — it either gets investment or removal.

## Common Rationalizations

| Rationalization | Reality |
|---|---|
| "It still works, why remove it?" | Working code that nobody maintains accumulates security debt and complexity. Maintenance cost grows silently. |
| "Someone might need it later" | If it's needed later, it can be rebuilt. Keeping unused code "just in case" costs more than rebuilding. |
| "The migration is too expensive" | Compare migration cost to ongoing maintenance cost over 2-3 years. Migration is usually cheaper long-term. |
| "We'll deprecate it after we finish the new system" | Deprecation planning starts at design time. By the time the new system is done, you'll have new priorities. Plan now. |
| "Users will migrate on their own" | They won't. Provide tooling, documentation, and incentives — or do the migration yourself (the Churn Rule). |
| "We can maintain both systems indefinitely" | Two systems doing the same thing is double the maintenance, testing, documentation, and onboarding cost. |

## Red Flags

- Deprecated systems with no replacement available
- Deprecation announcements with no migration tooling or documentation
- "Soft" deprecation that's been advisory for years with no progress
- Zombie code with no owner and active consumers
- New features added to a deprecated system (invest in the replacement instead)
- Deprecation without measuring current usage
- Removing code without verifying zero active consumers

## Verification

After completing a deprecation:

- [ ] Replacement is production-proven and covers all critical use cases
- [ ] Migration guide exists with concrete steps and examples
- [ ] All active consumers have been migrated (verified by metrics/logs)
- [ ] Old code, tests, documentation, and configuration are fully removed
- [ ] No references to the deprecated system remain in the codebase
- [ ] Deprecation notices are removed (they served their purpose)
````

</details>

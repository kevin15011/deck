# Publicación y lanzamiento

**Cuándo usar este contenido** — Preparar un despliegue a producción y su posible reversión.

[Índice de instrucciones](../README.md) · [Fuente](../../../crates/host/assets/session-skills.json) · [Licencia del paquete](../../../crates/host/assets/session-skills.LICENSE)

**Entrega bajo demanda.** La habilidad se carga por su identificador.

- Clave en el catálogo — `skills[name="shipping-and-launch"].resources["SKILL.md"].text`
- SHA-256 — `753b002793d79224d29cb5a20e39773b4cde320e0b6689eb87797284615f92dd`

## Traducción al español

> Traducción asistida por modelos locales. Para comprobar una condición o copiar un literal, consulte el original al final de la página.

**Descripción** — Prepare el lanzamiento en producción. Use esta habilidad cuando necesite una lista de comprobaciones previas, configure la supervisión, planifique un despliegue por etapas o defina una estrategia de reversión.

- `name` — `shipping-and-launch`



## Publicación y lanzamiento

### Sinopsis

Publique con confianza. Prepare la supervisión, el plan de reversión y criterios claros de éxito antes de desplegar. Cada lanzamiento debe ser reversible, observable e incremental.

### Cuándo usar

- Desplegar una función en producción por primera vez
- Publicar un cambio importante para los usuarios
- Migración de datos o infraestructura
- Abrir un programa beta o de acceso anticipado
- Cualquier despliegue que conlleva riesgo (todos ellos)

### Lista de verificación previa al lanzamiento

#### Calidad de código

- [ ] La versión candidata supera los controles obligatorios. Reutilice la evidencia coincidente según `deck-verification` si está disponible.
- [ ] La compilación finaliza correctamente sin advertencias
- [ ] El análisis de lint y la comprobación de tipos pasan
- [ ] Código revisado y aprobado
- [ ] No hay comentarios que deban resolverse antes del lanzamiento
- [ ] No hay declaraciones de depuración `console.log` en el código de producción
- [ ] El manejo de errores cubre los modos de fallo esperados

#### Seguridad

- [ ] No hay secretos en el código o control de versiones
- [ ] `npm audit` no muestra vulnerabilidades críticas o altas
- [ ] Validación de entrada en todos los puntos finales orientados al usuario
- [ ] Verificaciones de autenticación y autorización en su lugar
- [ ] Cabeceras de seguridad configuradas (CSP, HSTS, etc.)
- [ ] Se limita la frecuencia de las solicitudes a los endpoints de autenticación
- [ ] CORS configurado para orígenes específicos (no comodín)

#### Rendimiento

- [ ] Las Core Web Vitals están dentro de los umbrales de la categoría «Bueno»
- [ ] No hay consultas N+1 en las rutas críticas
- [ ] Imágenes optimizadas mediante compresión, tamaños adaptables y carga diferida
- [ ] Tamaño del paquete dentro del presupuesto
- [ ] Las consultas de la base de datos tienen índices apropiados
- [ ] Almacenamiento en caché configurado para activos estáticos y consultas repetidas

#### Accesibilidad

- [ ] La navegación por teclado funciona para todos los elementos interactivos
- [ ] El lector de pantalla puede transmitir el contenido y la estructura de la página
- [ ] El contraste de color cumple con las WCAG 2.1 AA (4.5 : 1 para texto)
- [ ] Gestión de enfoque correcta para modales y contenido dinámico
- [ ] Los mensajes de error son descriptivos y están asociados con los campos del formulario
- [ ] Ni axe-core ni Lighthouse muestran advertencias de accesibilidad

#### Infraestructura

- [ ] Variables de entorno configuradas en producción
- [ ] Migraciones de bases de datos aplicadas (o listas para aplicar)
- [ ] DNS y SSL configurados
- [ ] CDN configurado para activos estáticos
- [ ] Registro e informes de errores configurados
- [ ] El endpoint de comprobación de estado existe y responde

#### Documentación

- [ ] README actualizado con cualquier nuevo requisito de configuración
- [ ] Documentación API actual
- [ ] ADRs escritos para cualquier decisión arquitectónica
- [ ] Changelog actualizado
- [ ] Documentación de usuario actualizada (si corresponde)

### Estrategia de indicador de funcionalidad

Use indicadores de funcionalidad para separar el despliegue del código de su activación:

```typescript
// Feature flag check
const flags = await getFeatureFlags(userId);

if (flags.taskSharing) {
  // New feature: task sharing
  return <TaskSharingPanel task={task} />;
}

// Default: existing behavior
return null;
```

**Ejemplo de ciclo de vida de un indicador de funcionalidad**

1. Despliegue con el indicador desactivado. El código llega a producción sin activarse.
2. Actívelo para el equipo o el grupo beta y haga pruebas internas en producción.
3. Amplíe gradualmente la exposición al 5% → 25% → 50% → 100% de los usuarios.
4. Supervise en cada etapa la tasa de errores, el rendimiento y los comentarios de los usuarios.
5. Tras la activación completa, elimine el indicador y el código que ya no se ejecuta.

Cada indicador debe tener responsable y fecha de caducidad. Elimínelo dentro de las 2 semanas posteriores al lanzamiento completo. No anide indicadores, ya que las combinaciones crecen exponencialmente. Pruebe ambos estados en CI.

### Lanzamiento por etapas

#### Ejemplo de secuencia de despliegue

Antes del despliegue, elija los porcentajes, los períodos de observación, el grupo de comparación y los umbrales de detención. Compare los errores y la latencia del grupo canario con los del tráfico no afectado durante el mismo período. Pause el despliegue si las muestras son insuficientes o el grupo canario empeora, aunque las métricas globales parezcan buenas. Revierta el despliegue al alcanzar el umbral de detención acordado.

1. **Preproducción.** Compruebe los requisitos específicos de este entorno y reutilice los resultados de los controles coincidentes. Verifique manualmente el funcionamiento básico de los flujos críticos.
2. **Producción con el indicador desactivado.** Compruebe el estado del servicio y verifique que el sistema de supervisión no muestre errores nuevos.
3. **Activación interna.** El equipo usa la función en producción bajo supervisión durante 24 horas.
4. **Despliegue canario para el 5% de los usuarios.** Supervise errores, latencia y comportamiento. Compare las métricas con la referencia durante 24–48 horas. Avance solo si se cumplen todos los umbrales de la tabla.
5. **Aumento gradual al 25% → 50% → 100%.** Repita la supervisión en cada etapa y mantenga la posibilidad de volver al porcentaje anterior en cualquier momento.
6. **Activación completa.** Supervise durante 1 semana y retire el indicador.

#### Umbrales de decisión en cada etapa

Adapte estos umbrales ilustrativos para decidir en cada etapa si avanza, hace una pausa o revierte el despliegue.

| Métrica | Avanzar (verde) | Pausar e investigar (amarillo) | Revertir (rojo) |
|---|---|---|---|
| Tasa de errores | Dentro del 10% del valor de referencia | Entre un 10% y un 100% por encima | > 2 veces la referencia |
| Latencia P95 | Dentro del 20% del valor de referencia | Entre un 20% y un 50% por encima | Aumento > 50% |
| Errores de JavaScript en el cliente | Sin tipos de error nuevos | Errores nuevos en < 0.1% de sesiones | Errores nuevos en > 0.1% de sesiones |
| Métricas de negocio | Sin cambios o con mejora | Caída < 5% (posible ruido) | Caída > 5% |

#### Cuándo revertir

Revierta de inmediato si se cumple cualquiera de estas condiciones.

- La tasa de errores supera el doble del valor de referencia.
- La latencia P95 aumenta más del 50%.
- Se disparan los informes de problemas de los usuarios.
- Se detectan problemas de integridad de los datos.
- Se descubre una vulnerabilidad de seguridad.

### Monitoreo y Observabilidad

#### Qué monitorear

```
Métricas de aplicación:
├── Tasa de error (total y por punto final)
├── Tiempo de respuesta (p50, p95, p99)
├── Volumen de solicitudes
├── Usuarios activos
└── Métricas clave del negocio (conversión, participación)

Métricas de infraestructura:
├── Uso de CPU y memoria
├── Uso del grupo de conexiones de la base de datos
├── Espacio en disco
├── Latencia de red
└── Profundidad de la cola (si corresponde)

Métricas de cliente:
├── Core Web Vitals (LCP, INP, CLS)
├── Errores de JavaScript
├── Tasas de error de la API desde la perspectiva del cliente
└── Tiempo de carga de la página
```

#### Informe de errores

```typescript
// Set up error boundary with reporting
class ErrorBoundary extends React.Component {
  componentDidCatch(error: Error, info: React.ErrorInfo) {
    // Report to error tracking service
    reportError(error, {
      componentStack: info.componentStack,
      userId: getCurrentUser()?.id,
      page: window.location.pathname,
    });
  }

  render() {
    if (this.state.hasError) {
      return <ErrorFallback onRetry={() => this.setState({ hasError: false })} />;
    }
    return this.props.children;
  }
}

// Server-side error reporting
app.use((err: Error, req: Request, res: Response, next: NextFunction) => {
  reportError(err, {
    method: req.method,
    url: req.url,
    userId: req.user?.id,
  });

  // Don't expose internals to users
  res.status(500).json({
    error: { code: 'INTERNAL_ERROR', message: 'Something went wrong' },
  });
});
```

#### Verificación posterior al lanzamiento

En la primera hora después del lanzamiento:

```
1. Compruebe que el endpoint de estado devuelve el código HTTP 200.
2. Verificar el panel de control de errores (no hay nuevos tipos de errores)
3. Verificar la latencia (sin regresión)
4. Pruebe manualmente el flujo crítico de usuarios
5. Verificar que los registros fluyan y sean legibles
6. Confirmar que el mecanismo de reversión funciona (simule la reversión si es posible)
```

### Estrategia de reversión

Cada implementación necesita un plan de reversión antes de que ocurra:

```markdown
## Plan de reversión para [ Feature/Release ]

### Condiciones de activación
- Tasa de errores > 2 veces el valor de referencia
- Latencia P95 > [X]ms
- Informes de usuarios de [asunto específico]

### Pasos de reversión
1. Deshabilitar el indicador de funcionalidad (si corresponde)
   O
1. Restablecer el despliegue anterior aprobado mediante el procedimiento de reversión autorizado
2. Verificar reversión: comprobación de estado, monitoreo de errores
3. Comunicar: notificar la reversión al equipo

### Consideraciones de la base de datos
- La migración [X] tiene una reversión: `npx prisma migrate rollback`
- Datos insertados por la nueva función: [conservado / limpiado]

### Tiempo para retroceder
- Indicador de funcionalidad: < 1 minuto
- Volver a desplegar la versión anterior: < 5 minutos
- Reversión de la base de datos: < 15 minutos
```
### Vea también

Según los riesgos identificados, consulte las guías disponibles que correspondan. Use `security-and-hardening` para seguridad, `performance-optimization` para latencia o `web-quality-audit` para accesibilidad.

### Justificaciones habituales

| Racionalización | Realidad |
|---|---|
| «Si funciona en preproducción, funcionará en producción» | En producción cambian los datos, los patrones de tráfico y los casos límite. Supervise el sistema después del despliegue. |
| "No necesitamos indicadores de funcionalidad para esto" | Cada característica se beneficia de un interruptor de apagado. Incluso los cambios “simples” pueden romper las cosas. |
| «La supervisión supone trabajo adicional» | Sin supervisión, se enterará de los problemas por las quejas de los usuarios en lugar de detectarlos en los paneles. |
| "Agregaremos monitoreo más tarde" | Añadir antes del lanzamiento. No puedes depurar lo que no puedes ver. |
| «Revertir el despliegue es admitir el fracaso» | Revertir un despliegue es una decisión responsable. El fracaso sería publicar una función defectuosa. |

### Señales de alerta

- Implementación sin plan de reversión
- Sin monitoreo ni informes de errores en la producción
- Lanzamientos en los que se activa todo de una vez, sin un despliegue por etapas
- Indicadores de funcionalidad sin caducidad ni propietario
- Nadie monitorea el despliegue durante la primera hora
- Configuración del entorno de producción realizada por memoria, no por código
- "Es viernes por la tarde, vamos a enviarlo"

### Verificación

Antes de desplegar:

- [ ] Lista de verificación previa al lanzamiento completada (todas las secciones verdes)
- [ ] Indicador de característica configurado (si corresponde)
- [ ] Plan de reversión documentado
- [ ] Configuración de paneles de supervisión
- [ ] Equipo notificado del despliegue

Después de desplegar:

- [ ] La comprobación de estado devuelve el código HTTP 200
- [ ] La tasa de error es normal
- [ ] La latencia es normal
- [ ] El flujo crítico de usuarios funciona
- [ ] Se reciben registros de forma continua
- [ ] Se probó la reversión o se verificó que está lista para ejecutarse

## Original para cotejo

<details>
<summary>Comparar con el texto original íntegro</summary>

````text
---
name: shipping-and-launch
description: Prepares production launches. Use when preparing to deploy to production. Use when you need a pre-launch checklist, when setting up monitoring, when planning a staged rollout, or when you need a rollback strategy.
---

# Shipping and Launch

## Overview

Ship with confidence. The goal is not just to deploy — it's to deploy safely, with monitoring in place, a rollback plan ready, and a clear understanding of what success looks like. Every launch should be reversible, observable, and incremental.

## When to Use

- Deploying a feature to production for the first time
- Releasing a significant change to users
- Migrating data or infrastructure
- Opening a beta or early access program
- Any deployment that carries risk (all of them)

## The Pre-Launch Checklist

### Code Quality

- [ ] Required gates pass for this candidate. Reuse matching evidence under `deck-verification` when available
- [ ] Build succeeds with no warnings
- [ ] Lint and type checking pass
- [ ] Code reviewed and approved
- [ ] No TODO comments that should be resolved before launch
- [ ] No `console.log` debugging statements in production code
- [ ] Error handling covers expected failure modes

### Security

- [ ] No secrets in code or version control
- [ ] `npm audit` shows no critical or high vulnerabilities
- [ ] Input validation on all user-facing endpoints
- [ ] Authentication and authorization checks in place
- [ ] Security headers configured (CSP, HSTS, etc.)
- [ ] Rate limiting on authentication endpoints
- [ ] CORS configured to specific origins (not wildcard)

### Performance

- [ ] Core Web Vitals within "Good" thresholds
- [ ] No N+1 queries in critical paths
- [ ] Images optimized (compression, responsive sizes, lazy loading)
- [ ] Bundle size within budget
- [ ] Database queries have appropriate indexes
- [ ] Caching configured for static assets and repeated queries

### Accessibility

- [ ] Keyboard navigation works for all interactive elements
- [ ] Screen reader can convey page content and structure
- [ ] Color contrast meets WCAG 2.1 AA (4.5:1 for text)
- [ ] Focus management correct for modals and dynamic content
- [ ] Error messages are descriptive and associated with form fields
- [ ] No accessibility warnings in axe-core or Lighthouse

### Infrastructure

- [ ] Environment variables set in production
- [ ] Database migrations applied (or ready to apply)
- [ ] DNS and SSL configured
- [ ] CDN configured for static assets
- [ ] Logging and error reporting configured
- [ ] Health check endpoint exists and responds

### Documentation

- [ ] README updated with any new setup requirements
- [ ] API documentation current
- [ ] ADRs written for any architectural decisions
- [ ] Changelog updated
- [ ] User-facing documentation updated (if applicable)

## Feature Flag Strategy

Ship behind feature flags to decouple deployment from release:

```typescript
// Feature flag check
const flags = await getFeatureFlags(userId);

if (flags.taskSharing) {
  // New feature: task sharing
  return <TaskSharingPanel task={task} />;
}

// Default: existing behavior
return null;
```

**Example feature flag lifecycle:**

```
1. DEPLOY with flag OFF     → Code is in production but inactive
2. ENABLE for team/beta     → Internal testing in production environment
3. GRADUAL ROLLOUT          → 5% → 25% → 50% → 100% of users
4. MONITOR at each stage    → Watch error rates, performance, user feedback
5. CLEAN UP                 → Remove flag and dead code path after full rollout
```

**Rules:**
- Every feature flag has an owner and an expiration date
- Clean up flags within 2 weeks of full rollout
- Don't nest feature flags (creates exponential combinations)
- Test both flag states (on and off) in CI

## Staged Rollout

### Example rollout sequence

Choose percentages, observation windows, comparison cohort and halt thresholds
before rollout. Compare canary errors and latency with concurrent unaffected
traffic. Hold if samples are insufficient or the canary regresses even when
aggregate metrics look healthy. Roll back at the agreed stop threshold.

```
1. DEPLOY to staging
   └── Check staging-specific requirements and reuse matching gate results
   └── Manual smoke test of critical flows

2. DEPLOY to production (feature flag OFF)
   └── Verify deployment succeeded (health check)
   └── Check error monitoring (no new errors)

3. ENABLE for team (flag ON for internal users)
   └── Team uses the feature in production
   └── 24-hour monitoring window

4. CANARY rollout (flag ON for 5% of users)
   └── Monitor error rates, latency, user behavior
   └── Compare metrics: canary vs. baseline
   └── 24-48 hour monitoring window
   └── Advance only if all thresholds pass (see table below)

5. GRADUAL increase (25% -> 50% -> 100%)
   └── Same monitoring at each step
   └── Ability to roll back to previous percentage at any point

6. FULL rollout (flag ON for all users)
   └── Monitor for 1 week
   └── Clean up feature flag
```

### Rollout Decision Thresholds

Adapt these illustrative thresholds to decide whether to advance, hold, or roll back at each stage:

| Metric | Advance (green) | Hold and investigate (yellow) | Roll back (red) |
|--------|-----------------|-------------------------------|-----------------|
| Error rate | Within 10% of baseline | 10-100% above baseline | >2x baseline |
| P95 latency | Within 20% of baseline | 20-50% above baseline | >50% above baseline |
| Client JS errors | No new error types | New errors at <0.1% of sessions | New errors at >0.1% of sessions |
| Business metrics | Neutral or positive | Decline <5% (may be noise) | Decline >5% |

### When to Roll Back

Roll back immediately if:
- Error rate increases by more than 2x baseline
- P95 latency increases by more than 50%
- User-reported issues spike
- Data integrity issues detected
- Security vulnerability discovered

## Monitoring and Observability

### What to Monitor

```
Application metrics:
├── Error rate (total and by endpoint)
├── Response time (p50, p95, p99)
├── Request volume
├── Active users
└── Key business metrics (conversion, engagement)

Infrastructure metrics:
├── CPU and memory utilization
├── Database connection pool usage
├── Disk space
├── Network latency
└── Queue depth (if applicable)

Client metrics:
├── Core Web Vitals (LCP, INP, CLS)
├── JavaScript errors
├── API error rates from client perspective
└── Page load time
```

### Error Reporting

```typescript
// Set up error boundary with reporting
class ErrorBoundary extends React.Component {
  componentDidCatch(error: Error, info: React.ErrorInfo) {
    // Report to error tracking service
    reportError(error, {
      componentStack: info.componentStack,
      userId: getCurrentUser()?.id,
      page: window.location.pathname,
    });
  }

  render() {
    if (this.state.hasError) {
      return <ErrorFallback onRetry={() => this.setState({ hasError: false })} />;
    }
    return this.props.children;
  }
}

// Server-side error reporting
app.use((err: Error, req: Request, res: Response, next: NextFunction) => {
  reportError(err, {
    method: req.method,
    url: req.url,
    userId: req.user?.id,
  });

  // Don't expose internals to users
  res.status(500).json({
    error: { code: 'INTERNAL_ERROR', message: 'Something went wrong' },
  });
});
```

### Post-Launch Verification

In the first hour after launch:

```
1. Check health endpoint returns 200
2. Check error monitoring dashboard (no new error types)
3. Check latency dashboard (no regression)
4. Test the critical user flow manually
5. Verify logs are flowing and readable
6. Confirm rollback mechanism works (dry run if possible)
```

## Rollback Strategy

Every deployment needs a rollback plan before it happens:

```markdown
## Rollback Plan for [Feature/Release]

### Trigger Conditions
- Error rate > 2x baseline
- P95 latency > [X]ms
- User reports of [specific issue]

### Rollback Steps
1. Disable feature flag (if applicable)
   OR
1. Restore the approved previous deployment using the authorized rollback procedure
2. Verify rollback: health check, error monitoring
3. Communicate: notify team of rollback

### Database Considerations
- Migration [X] has a rollback: `npx prisma migrate rollback`
- Data inserted by new feature: [preserved / cleaned up]

### Time to Rollback
- Feature flag: < 1 minute
- Redeploy previous version: < 5 minutes
- Database rollback: < 15 minutes
```
## See Also

For identified risks, consult available domain guidance selectively. Use `security-and-hardening` for security, `performance-optimization` for latency or `web-quality-audit` for accessibility.

## Common Rationalizations

| Rationalization | Reality |
|---|---|
| "It works in staging, it'll work in production" | Production has different data, traffic patterns, and edge cases. Monitor after deploy. |
| "We don't need feature flags for this" | Every feature benefits from a kill switch. Even "simple" changes can break things. |
| "Monitoring is overhead" | Not having monitoring means you discover problems from user complaints instead of dashboards. |
| "We'll add monitoring later" | Add it before launch. You can't debug what you can't see. |
| "Rolling back is admitting failure" | Rolling back is responsible engineering. Shipping a broken feature is the failure. |

## Red Flags

- Deploying without a rollback plan
- No monitoring or error reporting in production
- Big-bang releases (everything at once, no staging)
- Feature flags with no expiration or owner
- No one monitoring the deploy for the first hour
- Production environment configuration done by memory, not code
- "It's Friday afternoon, let's ship it"

## Verification

Before deploying:

- [ ] Pre-launch checklist completed (all sections green)
- [ ] Feature flag configured (if applicable)
- [ ] Rollback plan documented
- [ ] Monitoring dashboards set up
- [ ] Team notified of deployment

After deploying:

- [ ] Health check returns 200
- [ ] Error rate is normal
- [ ] Latency is normal
- [ ] Critical user flow works
- [ ] Logs are flowing
- [ ] Rollback tested or verified ready
````

</details>

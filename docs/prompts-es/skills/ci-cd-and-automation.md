# Integración y entrega continuas

**Cuándo usar este contenido** — Configurar o modificar la automatización de compilaciones, pruebas y despliegues.

[Índice de instrucciones](../README.md) · [Fuente](../../../crates/host/assets/session-skills.json) · [Licencia del paquete](../../../crates/host/assets/session-skills.LICENSE)

**Entrega bajo demanda.** La habilidad se carga por su identificador.

- Clave en el catálogo — `skills[name="ci-cd-and-automation"].resources["SKILL.md"].text`
- SHA-256 — `495d731156fc09a36414e243ac12dab8c9f91dfc4a0241b09340a4b3d9c01db2`

## Traducción al español

> Traducción asistida por modelos locales. Para comprobar una condición o copiar un literal, consulte el original al final de la página.

**Descripción** — Automatiza la configuración de canalizaciones CI/CD. Utilícelo al configurar o modificar canalizaciones de compilación e implementación. Utilícelo cuando necesite automatizar controles de calidad, configurar ejecutores de pruebas en CI o establecer estrategias de implementación.

- `name` — `ci-cd-and-automation`



## CI/CD y automatización

### Sinopsis

Automatice los controles de calidad para que ningún cambio llegue a producción sin superar las pruebas, el análisis de lint, la comprobación de tipos y la compilación. En cada cambio, CI/CD hace cumplir las reglas de las demás habilidades y detecta lo que personas y agentes pasan por alto.

**Adelante los controles.** Detectar un error con el linter cuesta minutos. En producción, el mismo error puede costar horas. Ejecute el análisis estático antes de las pruebas, las pruebas antes de pasar a preproducción y la verificación de preproducción antes del despliegue en producción.

**Los ciclos cortos reducen el riesgo.** Es más sencillo depurar un despliegue con 3 cambios que uno con 30. Los lotes pequeños y las publicaciones frecuentes aumentan la confianza en el proceso.

### Cuándo usar

- Configurar el pipeline de CI de un nuevo proyecto
- Agregar o modificar comprobaciones automatizadas
- Configuración de pipelines de implementación
- Cuando un cambio debe desencadenar la verificación automatizada
- Depuración de fallos de CI

### Controles de calidad del pipeline

Cada cambio pasa por estas puertas antes de fusionarse:

```
Se abre una pull request
    │
    ▼
┌─────────────────┐
│   LINT CHECK │ eslint, prettier
│   ↓ aprobado │
│   COMPROBACIÓN DE TIPOS │ tsc --noEmit
│   ↓ aprobado │
│   PRUEBAS UNITARIAS │ jest/vitest
│   ↓ aprobado │
│   COMPILACIÓN │ npm run build
│   ↓ aprobado │
│   INTEGRACIÓN │ pruebas API/DB
│   ↓ aprobado │
│   E2E (opcional) │ Playwright/Cypress
│   ↓ aprobado │
│   Auditoría de seguridad │ npm
│   ↓ aprobado │
│   TAMAÑO DEL PAQUETE │ comprobación con bundlesize
└─────────────────┘
    │
    ▼
  Listo para la revisión
```

**No omita ningún control.** Si falla el linter, corrija el problema sin desactivar la regla. Si falla una prueba, corrija el código sin saltarse la prueba.

### Configuración de GitHub Actions

#### Pipeline básico de CI

```yaml
# .github/workflows/ci.yml
name: CI

on:
  pull_request:
    branches: [main]
  push:
    branches: [main]

jobs:
  quality:
    runs-on: ubuntu-latest
    steps:
      - uses: actions/checkout@v4

      - uses: actions/setup-node@v4
        with:
          node-version: '22'
          cache: 'npm'

      - name: Install dependencies
        run: npm ci

      - name: Lint
        run: npm run lint

      - name: Type check
        run: npx tsc --noEmit

      - name: Test
        run: npm test -- --coverage

      - name: Build
        run: npm run build

      - name: Security audit
        run: npm audit --audit-level=high
```

#### Con pruebas de integración de bases de datos

```yaml
  integration:
    runs-on: ubuntu-latest
    services:
      postgres:
        image: postgres:16
        env:
          POSTGRES_DB: testdb
          POSTGRES_USER: ci_user
          POSTGRES_PASSWORD: ${{ secrets.CI_DB_PASSWORD }}
        ports:
          - 5432:5432
        options: >-
          --health-cmd pg_isready
          --health-interval 10s
          --health-timeout 5s
          --health-retries 5

    steps:
      - uses: actions/checkout@v4
      - uses: actions/setup-node@v4
        with:
          node-version: '22'
          cache: 'npm'
      - run: npm ci
      - name: Run migrations
        run: npx prisma migrate deploy
        env:
          DATABASE_URL: postgresql://ci_user:${{ secrets.CI_DB_PASSWORD }}@localhost:5432/testdb
      - name: Integration tests
        run: npm run test:integration
        env:
          DATABASE_URL: postgresql://ci_user:${{ secrets.CI_DB_PASSWORD }}@localhost:5432/testdb
```

> **Nota:** Incluso para las bases de datos de prueba solo CI, use GitHub Secrets para credenciales en lugar de valores de codificación rígida. Esto crea buenos hábitos y evita la reutilización accidental de las credenciales de prueba en otros contextos.

#### Pruebas de extremo a extremo (E2E)

```yaml
  e2e:
    runs-on: ubuntu-latest
    steps:
      - uses: actions/checkout@v4
      - uses: actions/setup-node@v4
        with:
          node-version: '22'
          cache: 'npm'
      - run: npm ci
      - name: Install Playwright
        run: npx playwright install --with-deps chromium
      - name: Build
        run: npm run build
      - name: Run E2E tests
        run: npx playwright test
      - uses: actions/upload-artifact@v4
        if: failure()
        with:
          name: playwright-report
          path: playwright-report/
```

### Cómo comunicar a los agentes los fallos de CI

Cuando falla la CI, devuelva la información del fallo al agente para que pueda corregirlo.

```
Falla CI
    │
    ▼
Copiar la salida de error
    │
    ▼
Envíe al agente este mensaje:
"El pipeline de CI falló con este error:
[pegar error específico]
Corrija el problema y verifíquelo localmente antes de volver a hacer push."
    │
    ▼
El agente corrige el error → hace push → CI vuelve a ejecutarse
```

**Patrones clave:**

```
Fallo de lint → El agente ejecuta `npm run lint --fix` y hace commit
Error de tipo  → El agente lee la ubicación del error y corrige el tipo
Fallo de prueba sin explicación → Aísle la causa con debugging-and-error-recovery si está disponible
Error de compilación → El agente comprueba la configuración y las dependencias
```

### Estrategias de despliegue

#### Despliegues de vista previa

Cada PR obtiene una implementación de vista previa para pruebas manuales:

```yaml
# Deploy preview on PR (Vercel/Netlify/etc.)
deploy-preview:
  runs-on: ubuntu-latest
  if: github.event_name == 'pull_request'
  steps:
    - uses: actions/checkout@v4
    - name: Deploy preview
      run: npx vercel --token=${{ secrets.VERCEL_TOKEN }}
```

#### Indicadores de funcionalidad

Los indicadores separan el despliegue del código de la publicación de una función. Permiten gestionar funciones incompletas o de riesgo.

- **Desplegar sin activar.** Integre pronto en la rama principal y active la función cuando esté lista.
- **Revertir sin desplegar otra vez.** Desactive el indicador en vez de revertir el código.
- **Probar con un grupo reducido.** Active primero para el 1% de los usuarios, luego para el 10% y por último para el 100%.
- **Hacer pruebas A/B.** Compare el comportamiento con y sin la función.

```typescript
// Simple feature flag pattern
if (featureFlags.isEnabled('new-checkout-flow', { userId })) {
  return renderNewCheckout();
}
return renderLegacyCheckout();
```

**Ciclo de vida del indicador.** Créelo, actívelo para pruebas, realice el despliegue canario y extiéndalo a todos los usuarios. Después elimine el indicador y el código inactivo. Fije una fecha de retirada al crearlo para evitar que se convierta en deuda técnica.

#### Lanzamientos por etapas

```
Se integra la PR en la rama principal
    │
    ▼
  Despliegue en preproducción (automático)
    │ Verificación manual
    ▼
  Despliegue en producción (manual o automático tras preproducción)
    │
    ▼
  Monitorear errores (ventana de 15 minutos)
    │
    ├── Errores detectados → Reversión
    └── Limpiar → Hecho
```

#### Plan de reversión

Cada despliegue debe ser reversible:

```yaml
# Manual rollback workflow
name: Rollback
on:
  workflow_dispatch:
    inputs:
      version:
        description: 'Version to rollback to'
        required: true

jobs:
  rollback:
    runs-on: ubuntu-latest
    steps:
      - name: Rollback deployment
        env:
          DEPLOYMENT_ID: ${{ inputs.version }}
        shell: bash
        run: |
          [[ "$DEPLOYMENT_ID" =~ ^dpl_[a-zA-Z0-9]+$ ]] || exit 1
          npx vercel rollback "$DEPLOYMENT_ID"
```

### Gestión de entornos

```
.env.example       → En Git (plantilla para desarrolladores)
.env                → Fuera de Git (desarrollo local)
.env.test           → En Git (entorno de prueba, sin secretos reales)
Secretos de CI          → Almacenado en GitHub Secrets / bóveda
Secretos de producción  → Almacenado en la plataforma de implementación / bóveda
```

CI nunca debe tener acceso a los secretos de producción. Use secretos separados para las pruebas de CI.

### Automatización más allá de CI

#### Dependabot / Renovate

```yaml
# .github/dependabot.yml
version: 2
updates:
  - package-ecosystem: npm
    directory: /
    schedule:
      interval: weekly
    open-pull-requests-limit: 5
```

#### Responsable de mantener la compilación operativa (Build Cop)

Asigne a una persona la responsabilidad de mantener operativa la CI. Si falla la compilación, quien ejerce el rol de Build Cop debe corregir o revertir el cambio. Esa responsabilidad no recae en quien introdujo el fallo. Así se evita que se acumulen fallos mientras todos esperan que otra persona los resuelva.

#### Controles de las pull requests

- **Revisiones requeridas:** Al menos 1 aprobación antes de fusionar
- **Verificaciones de estado requeridas:** El CI debe pasar antes de fusionarse
- **Protección de ramas:** Prohíba los push forzados a la rama principal
- **Autofusión:** Si todos los controles pasan y la PR está aprobada, se fusiona automáticamente

### Optimización CI

Cuando el pipeline exceda los 10 minutos, aplique estas estrategias en orden de impacto:

```
¿El pipeline tarda demasiado?
├── Almacene las dependencias en caché
│   └── Use actions/cache o la opción de caché de setup-node para node_modules
├── Ejecutar trabajos en paralelo
│   └── Ejecute lint, comprobación de tipos, pruebas y compilación en trabajos paralelos independientes
├── Solo corre lo que cambió
│   └── Use filtros de ruta para omitir trabajos sin relación con el cambio, como las pruebas E2E en un PR que solo modifica documentación.
├── Usar compilaciones de matriz
│   └── Distribuya la suite de pruebas entre varios ejecutores
├── Optimizar el conjunto de pruebas
│   └── Retire las pruebas lentas de la ruta crítica, ejecútelas en un horario
└── Usar ejecutores con más recursos
    └── Para compilaciones intensivas en CPU, use ejecutores más potentes de GitHub o propios
```

**Ejemplo: caching y paralelismo**
```yaml
jobs:
  lint:
    runs-on: ubuntu-latest
    steps:
      - uses: actions/checkout@v4
      - uses: actions/setup-node@v4
        with: { node-version: '22', cache: 'npm' }
      - run: npm ci
      - run: npm run lint

  typecheck:
    runs-on: ubuntu-latest
    steps:
      - uses: actions/checkout@v4
      - uses: actions/setup-node@v4
        with: { node-version: '22', cache: 'npm' }
      - run: npm ci
      - run: npx tsc --noEmit

  test:
    runs-on: ubuntu-latest
    steps:
      - uses: actions/checkout@v4
      - uses: actions/setup-node@v4
        with: { node-version: '22', cache: 'npm' }
      - run: npm ci
      - run: npm test -- --coverage
```

### Justificaciones habituales

| Racionalización | Realidad |
|---|---|
| "La CI es demasiado lenta" | Optimizar la canalización (ver Optimización de CI más abajo), no se salte. Un pipeline de 5 minutos evita horas de depuración. |
| "Este cambio es trivial, omita CI" | Incluso un cambio trivial puede romper la compilación. El CI es rápido para cambios triviales de todos modos. |
| "La prueba es intermitente, solo re-ejecutar" | Pruebas intermitentes enmascaran errores reales y desperdician el tiempo de todos. Corrija la inestabilidad. |
| "Vamos a añadir CI más tarde" | Los proyectos sin CI acumulan estados rotos. Configurarlo el primer día. |
| “Las pruebas manuales son suficientes” | Las pruebas manuales no escalan y no son repetibles. Automatizar lo que puedas. |

### Señales de alerta

- No hay pipeline CI en el proyecto
- Fallas de CI ignoradas o silenciadas
- Pruebas deshabilitadas en CI para hacer pasar el pipeline
- Se despliega en producción sin verificar en preproducción
- Sin mecanismo de retroceso
- Secretos almacenados en archivos de configuración de código o CI (no administrador de secretos)
- Tiempos CI largos sin esfuerzo de optimización

### Verificación

Después de configurar o modificar CI:

- [ ] Todas las controles de calidad están presentes (lint, tipos, pruebas, compilación, auditoría)
- [ ] El pipeline se ejecuta en cada PR y cada push a la rama principal
- [ ] Los fallos bloquean la fusión (protección de ramas configurada)
- [ ] Los resultados de CI vuelven al ciclo de desarrollo
- [ ] Los secretos se almacenan en el administrador de secretos, no en código
- [ ] El despliegue tiene un mecanismo de retroceso
- [ ] El pipeline funciona en menos de 10 minutos para el conjunto de pruebas

## Original para cotejo

<details>
<summary>Comparar con el texto original íntegro</summary>

````text
---
name: ci-cd-and-automation
description: Automates CI/CD pipeline setup. Use when setting up or modifying build and deployment pipelines. Use when you need to automate quality gates, configure test runners in CI, or establish deployment strategies.
---

# CI/CD and Automation

## Overview

Automate quality gates so that no change reaches production without passing tests, lint, type checking, and build. CI/CD is the enforcement mechanism for every other skill — it catches what humans and agents miss, and it does so consistently on every single change.

**Shift Left:** Catch problems as early in the pipeline as possible. A bug caught in linting costs minutes; the same bug caught in production costs hours. Move checks upstream — static analysis before tests, tests before staging, staging before production.

**Faster is Safer:** Smaller batches and more frequent releases reduce risk, not increase it. A deployment with 3 changes is easier to debug than one with 30. Frequent releases build confidence in the release process itself.

## When to Use

- Setting up a new project's CI pipeline
- Adding or modifying automated checks
- Configuring deployment pipelines
- When a change should trigger automated verification
- Debugging CI failures

## The Quality Gate Pipeline

Every change goes through these gates before merge:

```
Pull Request Opened
    │
    ▼
┌─────────────────┐
│   LINT CHECK     │  eslint, prettier
│   ↓ pass         │
│   TYPE CHECK     │  tsc --noEmit
│   ↓ pass         │
│   UNIT TESTS     │  jest/vitest
│   ↓ pass         │
│   BUILD          │  npm run build
│   ↓ pass         │
│   INTEGRATION    │  API/DB tests
│   ↓ pass         │
│   E2E (optional) │  Playwright/Cypress
│   ↓ pass         │
│   SECURITY AUDIT │  npm audit
│   ↓ pass         │
│   BUNDLE SIZE    │  bundlesize check
└─────────────────┘
    │
    ▼
  Ready for review
```

**No gate can be skipped.** If lint fails, fix lint — don't disable the rule. If a test fails, fix the code — don't skip the test.

## GitHub Actions Configuration

### Basic CI Pipeline

```yaml
# .github/workflows/ci.yml
name: CI

on:
  pull_request:
    branches: [main]
  push:
    branches: [main]

jobs:
  quality:
    runs-on: ubuntu-latest
    steps:
      - uses: actions/checkout@v4

      - uses: actions/setup-node@v4
        with:
          node-version: '22'
          cache: 'npm'

      - name: Install dependencies
        run: npm ci

      - name: Lint
        run: npm run lint

      - name: Type check
        run: npx tsc --noEmit

      - name: Test
        run: npm test -- --coverage

      - name: Build
        run: npm run build

      - name: Security audit
        run: npm audit --audit-level=high
```

### With Database Integration Tests

```yaml
  integration:
    runs-on: ubuntu-latest
    services:
      postgres:
        image: postgres:16
        env:
          POSTGRES_DB: testdb
          POSTGRES_USER: ci_user
          POSTGRES_PASSWORD: ${{ secrets.CI_DB_PASSWORD }}
        ports:
          - 5432:5432
        options: >-
          --health-cmd pg_isready
          --health-interval 10s
          --health-timeout 5s
          --health-retries 5

    steps:
      - uses: actions/checkout@v4
      - uses: actions/setup-node@v4
        with:
          node-version: '22'
          cache: 'npm'
      - run: npm ci
      - name: Run migrations
        run: npx prisma migrate deploy
        env:
          DATABASE_URL: postgresql://ci_user:${{ secrets.CI_DB_PASSWORD }}@localhost:5432/testdb
      - name: Integration tests
        run: npm run test:integration
        env:
          DATABASE_URL: postgresql://ci_user:${{ secrets.CI_DB_PASSWORD }}@localhost:5432/testdb
```

> **Note:** Even for CI-only test databases, use GitHub Secrets for credentials rather than hardcoding values. This builds good habits and prevents accidental reuse of test credentials in other contexts.

### E2E Tests

```yaml
  e2e:
    runs-on: ubuntu-latest
    steps:
      - uses: actions/checkout@v4
      - uses: actions/setup-node@v4
        with:
          node-version: '22'
          cache: 'npm'
      - run: npm ci
      - name: Install Playwright
        run: npx playwright install --with-deps chromium
      - name: Build
        run: npm run build
      - name: Run E2E tests
        run: npx playwright test
      - uses: actions/upload-artifact@v4
        if: failure()
        with:
          name: playwright-report
          path: playwright-report/
```

## Feeding CI Failures Back to Agents

The power of CI with AI agents is the feedback loop. When CI fails:

```
CI fails
    │
    ▼
Copy the failure output
    │
    ▼
Feed it to the agent:
"The CI pipeline failed with this error:
[paste specific error]
Fix the issue and verify locally before pushing again."
    │
    ▼
Agent fixes → pushes → CI runs again
```

**Key patterns:**

```
Lint failure → Agent runs `npm run lint --fix` and commits
Type error  → Agent reads the error location and fixes the type
Unexplained test failure → isolate with debugging-and-error-recovery if available
Build error → Agent checks config and dependencies
```

## Deployment Strategies

### Preview Deployments

Every PR gets a preview deployment for manual testing:

```yaml
# Deploy preview on PR (Vercel/Netlify/etc.)
deploy-preview:
  runs-on: ubuntu-latest
  if: github.event_name == 'pull_request'
  steps:
    - uses: actions/checkout@v4
    - name: Deploy preview
      run: npx vercel --token=${{ secrets.VERCEL_TOKEN }}
```

### Feature Flags

Feature flags decouple deployment from release. Deploy incomplete or risky features behind flags so you can:

- **Ship code without enabling it.** Merge to main early, enable when ready.
- **Roll back without redeploying.** Disable the flag instead of reverting code.
- **Canary new features.** Enable for 1% of users, then 10%, then 100%.
- **Run A/B tests.** Compare behavior with and without the feature.

```typescript
// Simple feature flag pattern
if (featureFlags.isEnabled('new-checkout-flow', { userId })) {
  return renderNewCheckout();
}
return renderLegacyCheckout();
```

**Flag lifecycle:** Create → Enable for testing → Canary → Full rollout → Remove the flag and dead code. Flags that live forever become technical debt — set a cleanup date when you create them.

### Staged Rollouts

```
PR merged to main
    │
    ▼
  Staging deployment (auto)
    │ Manual verification
    ▼
  Production deployment (manual trigger or auto after staging)
    │
    ▼
  Monitor for errors (15-minute window)
    │
    ├── Errors detected → Rollback
    └── Clean → Done
```

### Rollback Plan

Every deployment should be reversible:

```yaml
# Manual rollback workflow
name: Rollback
on:
  workflow_dispatch:
    inputs:
      version:
        description: 'Version to rollback to'
        required: true

jobs:
  rollback:
    runs-on: ubuntu-latest
    steps:
      - name: Rollback deployment
        env:
          DEPLOYMENT_ID: ${{ inputs.version }}
        shell: bash
        run: |
          [[ "$DEPLOYMENT_ID" =~ ^dpl_[a-zA-Z0-9]+$ ]] || exit 1
          npx vercel rollback "$DEPLOYMENT_ID"
```

## Environment Management

```
.env.example       → Committed (template for developers)
.env                → NOT committed (local development)
.env.test           → Committed (test environment, no real secrets)
CI secrets          → Stored in GitHub Secrets / vault
Production secrets  → Stored in deployment platform / vault
```

CI should never have production secrets. Use separate secrets for CI testing.

## Automation Beyond CI

### Dependabot / Renovate

```yaml
# .github/dependabot.yml
version: 2
updates:
  - package-ecosystem: npm
    directory: /
    schedule:
      interval: weekly
    open-pull-requests-limit: 5
```

### Build Cop Role

Designate someone responsible for keeping CI green. When the build breaks, the Build Cop's job is to fix or revert — not the person whose change caused the break. This prevents broken builds from accumulating while everyone assumes someone else will fix it.

### PR Checks

- **Required reviews:** At least 1 approval before merge
- **Required status checks:** CI must pass before merge
- **Branch protection:** No force-pushes to main
- **Auto-merge:** If all checks pass and approved, merge automatically

## CI Optimization

When the pipeline exceeds 10 minutes, apply these strategies in order of impact:

```
Slow CI pipeline?
├── Cache dependencies
│   └── Use actions/cache or setup-node cache option for node_modules
├── Run jobs in parallel
│   └── Split lint, typecheck, test, build into separate parallel jobs
├── Only run what changed
│   └── Use path filters to skip unrelated jobs (e.g., skip e2e for docs-only PRs)
├── Use matrix builds
│   └── Shard test suites across multiple runners
├── Optimize the test suite
│   └── Remove slow tests from the critical path, run them on a schedule instead
└── Use larger runners
    └── GitHub-hosted larger runners or self-hosted for CPU-heavy builds
```

**Example: caching and parallelism**
```yaml
jobs:
  lint:
    runs-on: ubuntu-latest
    steps:
      - uses: actions/checkout@v4
      - uses: actions/setup-node@v4
        with: { node-version: '22', cache: 'npm' }
      - run: npm ci
      - run: npm run lint

  typecheck:
    runs-on: ubuntu-latest
    steps:
      - uses: actions/checkout@v4
      - uses: actions/setup-node@v4
        with: { node-version: '22', cache: 'npm' }
      - run: npm ci
      - run: npx tsc --noEmit

  test:
    runs-on: ubuntu-latest
    steps:
      - uses: actions/checkout@v4
      - uses: actions/setup-node@v4
        with: { node-version: '22', cache: 'npm' }
      - run: npm ci
      - run: npm test -- --coverage
```

## Common Rationalizations

| Rationalization | Reality |
|---|---|
| "CI is too slow" | Optimize the pipeline (see CI Optimization below), don't skip it. A 5-minute pipeline prevents hours of debugging. |
| "This change is trivial, skip CI" | Trivial changes break builds. CI is fast for trivial changes anyway. |
| "The test is flaky, just re-run" | Flaky tests mask real bugs and waste everyone's time. Fix the flakiness. |
| "We'll add CI later" | Projects without CI accumulate broken states. Set it up on day one. |
| "Manual testing is enough" | Manual testing doesn't scale and isn't repeatable. Automate what you can. |

## Red Flags

- No CI pipeline in the project
- CI failures ignored or silenced
- Tests disabled in CI to make the pipeline pass
- Production deploys without staging verification
- No rollback mechanism
- Secrets stored in code or CI config files (not secrets manager)
- Long CI times with no optimization effort

## Verification

After setting up or modifying CI:

- [ ] All quality gates are present (lint, types, tests, build, audit)
- [ ] Pipeline runs on every PR and push to main
- [ ] Failures block merge (branch protection configured)
- [ ] CI results feed back into the development loop
- [ ] Secrets are stored in the secrets manager, not in code
- [ ] Deployment has a rollback mechanism
- [ ] Pipeline runs in under 10 minutes for the test suite
````

</details>

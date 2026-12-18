# Seguridad y protección del sistema

**Cuándo usar este contenido** — Revisar entradas del usuario, autenticación y posibles vulnerabilidades.

[Índice de instrucciones](../README.md) · [Fuente](../../../crates/host/assets/session-skills.json) · [Licencia del paquete](../../../crates/host/assets/session-skills.LICENSE)

**Entrega bajo demanda.** La habilidad se carga por su identificador.

- Clave en el catálogo — `skills[name="security-and-hardening"].resources["SKILL.md"].text`
- SHA-256 — `b0579e232df5c05ee495e985f49c7d2ba3dc013e683de28587d776787cd536d1`

## Traducción al español

> Traducción asistida por modelos locales. Para comprobar una condición o copiar un literal, consulte el original al final de la página.

**Descripción** — Refuerza el código contra vulnerabilidades. Uso cuando se maneja la entrada de usuario, autenticación, almacenamiento de datos o integraciones externas. Uso cuando se construye cualquier característica que acepta datos no confiables, administra sesiones de usuario o interactúa con servicios de terceros.

- `name` — `security-and-hardening`



## Seguridad y protección del sistema

### Sinopsis

Prácticas de desarrollo de seguridad primero para aplicaciones web. Trata cada entrada externa como hostil, cada secreto como sagrado, y cada verificación de autorización como obligatoria. La seguridad no es una fase — es una restricción en cada línea de código que toca los datos del usuario, la autenticación o los sistemas externos.

### Cuándo usar

- Crear cualquier cosa que acepte la entrada del usuario
- Implementación de autenticación o autorización
- Almacenar o transmitir datos sensibles
- Integración con API o servicios externos
- Agregar archivos cargados, webhooks o devoluciones de llamada
- Manejo de pagos o datos PII

### El sistema de límites de tres niveles

#### Siempre (sin excepciones)

- **Validar toda la entrada externa** en el límite del sistema (rutas API, controladores de formularios)
- **Parametrizar todas las consultas de la base de datos** — nunca concatenar la entrada del usuario en SQL
- **Codifique la salida** para evitar XSS (use el escape automático del marco, no lo pase por alto)
- **Usar HTTPS** para toda comunicación externa
- **Calcule el hash de las contraseñas** según la política indicada más adelante. Nunca las almacene en texto plano.
- **Establecer encabezados de seguridad** (CSP, HSTS, X-Frame-Options, X-Content-Type-Options)
- **Use cookies con httpOnly, secure y sameSite** para las sesiones
- **Ejecutar `npm audit`** (o equivalente) antes de cada lanzamiento

#### Preguntar primero (requiere aprobación humana)

- Agregar nuevos flujos de autenticación o cambiar la lógica de autenticación
- Almacenar nuevas categorías de datos sensibles (PII, información de pago)
- Añadir nuevas integraciones de servicios externos
- Cambio de la configuración CORS
- Agregar controladores de carga de archivos
- Cambiar las restricciones de frecuencia o velocidad de las solicitudes
- Concesión de permisos o roles elevados

#### Nunca lo haga

- **Nunca incluya secretos** en el control de versiones (claves API, contraseñas, tokens)
- **Nunca registre datos confidenciales** (contraseñas, tokens, números completos de tarjetas de crédito)
- **Nunca confíe en la validación del lado del cliente** como límite de seguridad
- **Nunca deshabilite los encabezados de seguridad** por conveniencia
- **Nunca use `eval()` o `innerHTML`** con datos proporcionados por el usuario
- **Nunca almacene sesiones en un almacenamiento accesible por el cliente** (localStorage para tokens de autenticación)
- **Nunca exponga trazas de pila** o detalles de error internos para los usuarios

### Prevención de riesgos del OWASP Top 10

#### 1. Inyección (SQL, NoSQL, comandos del sistema operativo)

```typescript
// BAD: SQL injection via string concatenation
const query = `SELECT * FROM users WHERE id = '${userId}'`;

// GOOD: Parameterized query
const user = await db.query('SELECT * FROM users WHERE id = $1', [userId]);

// GOOD: ORM with parameterized input
const user = await prisma.user.findUnique({ where: { id: userId } });
```

#### 2. Fallos de autenticación

Use una biblioteca de gestión de contraseñas con mantenimiento activo y una sal aleatoria única por contraseña. Siga la [guía de OWASP sobre almacenamiento de contraseñas](https://cheatsheetseries.owasp.org/cheatsheets/Password_Storage_Cheat_Sheet.html) y mida el rendimiento de la política bajo la carga prevista.

- Prefiera Argon2id con al menos 19 MiB de memoria, dos iteraciones y paralelismo de uno.
- Si no está disponible, use scrypt con N = 2^17, r = 8 y p = 1 o una configuración compatible más robusta.
- Reserve bcrypt para verificar contraseñas heredadas. Para escrituras en sistemas heredados, procure usar un coste de 12 o más. Aplique el límite de entrada de 72 bytes sin truncar en silencio y actualice los hashes tras una verificación satisfactoria.

```typescript
// Session management
app.use(session({
  secret: process.env.SESSION_SECRET,  // From environment, not code
  resave: false,
  saveUninitialized: false,
  cookie: {
    httpOnly: true,     // Not accessible via JavaScript
    secure: true,       // HTTPS only
    sameSite: 'lax',    // CSRF protection
    maxAge: 24 * 60 * 60 * 1000,  // 24 hours
  },
}));
```

#### 3. Scripting de sitios cruzados (XSS)

```typescript
// BAD: Rendering user input as HTML
element.innerHTML = userInput;

// GOOD: Use framework auto-escaping (React does this by default)
return <div>{userInput}</div>;

// If you MUST render HTML, sanitize first
import DOMPurify from 'dompurify';
const clean = DOMPurify.sanitize(userInput);
```

#### 4. Fallos de control de acceso

```typescript
// Always check authorization, not just authentication
app.patch('/api/tasks/:id', authenticate, async (req, res) => {
  const task = await taskService.findById(req.params.id);

  // Check that the authenticated user owns this resource
  if (task.ownerId !== req.user.id) {
    return res.status(403).json({
      error: { code: 'FORBIDDEN', message: 'Not authorized to modify this task' }
    });
  }

  // Proceed with update
  const updated = await taskService.update(req.params.id, req.body);
  return res.json(updated);
});
```

#### 5. Configuración incorrecta de seguridad

```typescript
// Security headers (use helmet for Express)
import helmet from 'helmet';
app.use(helmet());

// Content Security Policy
app.use(helmet.contentSecurityPolicy({
  directives: {
    defaultSrc: ["'self'"],
    scriptSrc: ["'self'"],
    styleSrc: ["'self'", "'unsafe-inline'"],  // Tighten if possible
    imgSrc: ["'self'", 'data:', 'https:'],
    connectSrc: ["'self'"],
  },
}));

// CORS — restrict to known origins
app.use(cors({
  origin: process.env.ALLOWED_ORIGINS?.split(',') || 'http://localhost:3000',
  credentials: true,
}));
```

#### 6. Exposición de datos sensibles

```typescript
// Never return sensitive fields in API responses
function sanitizeUser(user: UserRecord): PublicUser {
  const { passwordHash, resetToken, ...publicFields } = user;
  return publicFields;
}

// Use environment variables for secrets
const API_KEY = process.env.STRIPE_API_KEY;
if (!API_KEY) throw new Error('STRIPE_API_KEY not configured');
```

### Patrones de validación de entrada

#### Validación de esquemas en los límites

```typescript
import { z } from 'zod';

const CreateTaskSchema = z.object({
  title: z.string().min(1).max(200).trim(),
  description: z.string().max(2000).optional(),
  priority: z.enum(['low', 'medium', 'high']).default('medium'),
  dueDate: z.string().datetime().optional(),
});

// Validate at the route handler
app.post('/api/tasks', async (req, res) => {
  const result = CreateTaskSchema.safeParse(req.body);
  if (!result.success) {
    return res.status(422).json({
      error: {
        code: 'VALIDATION_ERROR',
        message: 'Invalid input',
        details: result.error.flatten(),
      },
    });
  }
  // result.data is now typed and validated
  const task = await taskService.create(result.data);
  return res.status(201).json(task);
});
```

#### Seguridad de la carga de archivos

```typescript
// Restrict file types and sizes
const ALLOWED_TYPES = ['image/jpeg', 'image/png', 'image/webp'];
const MAX_SIZE = 5 * 1024 * 1024; // 5MB

function validateUpload(file: UploadedFile) {
  if (!ALLOWED_TYPES.includes(file.mimetype)) {
    throw new ValidationError('File type not allowed');
  }
  if (file.size > MAX_SIZE) {
    throw new ValidationError('File too large (max 5MB)');
  }
  // Don't trust the file extension — check magic bytes if critical
}
```

### Resultados de npm audit

No todos los hallazgos de auditoría requieren una acción inmediata. Utilice este árbol de decisiones:

```
npm audit informa de una vulnerabilidad
├── Gravedad: crítica o alta
│   ├── ¿Puede la aplicación llegar a ejecutar el código vulnerable?
│   │   ├── SÍ → Corrija el problema de inmediato. Actualice, parchee o sustituya la dependencia.
│   │   └── NO (dependencia exclusiva de desarrollo o ruta de código sin uso) → Corríjalo pronto, sin bloquear la entrega.
│   └── ¿Hay una solución disponible?
│       ├── SÍ → Actualice a la versión corregida.
│       └── NO → Busque soluciones provisionales, considere sustituir la dependencia o añádala a la lista de excepciones con una fecha de revisión.
├── Gravedad: moderada
│   ├── ¿Puede ejecutarse en producción? → Corrija el problema en el próximo ciclo de lanzamiento.
│   └── ¿Solo se usa en desarrollo? → Registre la tarea como pendiente y corríjala cuando sea conveniente.
└── Gravedad: baja
    └── Seguimiento y corrección durante las actualizaciones de dependencias regulares
```

**Preguntas clave:**
- ¿La función vulnerable se llama realmente en su ruta de código?
- ¿Es la dependencia una dependencia en tiempo de ejecución o solo dev?
- ¿Es la vulnerabilidad explotable dado el contexto de implementación (e.g ., una vulnerabilidad del lado del servidor en una aplicación solo para clientes)?

Cuando aplace una corrección, documente el motivo y establezca una fecha de revisión.

### Límites de frecuencia de solicitudes

```typescript
import rateLimit from 'express-rate-limit';

// General API rate limit
app.use('/api/', rateLimit({
  windowMs: 15 * 60 * 1000, // 15 minutes
  max: 100,                   // 100 requests per window
  standardHeaders: true,
  legacyHeaders: false,
}));

// Stricter limit for auth endpoints
app.use('/api/auth/', rateLimit({
  windowMs: 15 * 60 * 1000,
  max: 10,  // 10 attempts per 15 minutes
}));
```

### Gestión de secretos

```
Archivos .env:
  ├── .env.example  → En Git (plantilla con valores de marcador de posición)
  ├── .env          → Fuera de Git (contiene secretos reales)
  └── .env.local    → Fuera de Git (ajustes locales)

.gitignore debe incluir:
  .env
  .env.local
  .env. * .local
  *.pem
  *.key
```

**Compruebe siempre antes de hacer commit:**
```bash
# Check for accidentally staged secrets
git diff --cached | grep -i "password\|secret\|api_key\|token"
```

### Lista de verificación de revisión de seguridad

```markdown
### Autenticación
- [ ] Los hashes de las contraseñas cumplen la política anterior para cada algoritmo
- [ ] Los tokens de sesión son httpOnly, seguros, sameSite
- [ ] Login tiene límite de velocidad
- [ ] Los tokens de restablecimiento de contraseña caducan

### Autorización
- [ ] Cada punto final comprueba los permisos de usuario
- [ ] Los usuarios solo pueden acceder a sus propios recursos.
- [ ] Las acciones de administrador requieren verificación de roles de administrador

### Entrada
- [ ] Toda la entrada de usuario validada en el límite
- [ ] Las consultas SQL se parametrizan
- [ ] La salida HTML es encoded/escaped

### Datos
- [ ] No hay secretos en el código o control de versiones
- [ ] Campos sensibles excluidos de las respuestas API
- [ ] PII encriptada en reposo (si corresponde)

### Infraestructura
- [ ] Cabeceras de seguridad configuradas (CSP, HSTS, etc.)
- [ ] CORS restringido a orígenes conocidos
- [ ] Dependencias auditadas por vulnerabilidades
- [ ] Los mensajes de error no exponen aspectos internos
```

### Justificaciones habituales

| Racionalización | Realidad |
|---|---|
| “Esta es una herramienta interna, la seguridad no importa” | Las herramientas internas se ven comprometidas. Los atacantes apuntan al eslabón más débil. |
| "Agregaremos seguridad más tarde" | La modernización de seguridad es 10x más difícil que construirlo. Ahora añádelo. |
| "Nadie intentaría explotar esto" | Los escáneres automáticos lo encontrarán. La seguridad por oscuridad no es seguridad. |
| "El marco maneja la seguridad" | Los marcos proporcionan herramientas, no garantías. Todavía necesitas usarlos correctamente. |
| "Es sólo un prototipo" | Los prototipos se convierten en producción. Hábitos de seguridad desde el primer día. |

### Señales de alerta

- Entrada de usuario pasó directamente a consultas de base de datos, comandos de shell, o representación HTML
- Secretos en el código fuente o en el historial de commits
- API sin verificación de autenticación o autorización
- Falta configuración CORS o orígenes comodín ( `*` )
- Sin limitación de velocidad en los puntos finales de autenticación
- Rastros de pila o errores internos expuestos a los usuarios
- Dependencias con vulnerabilidades críticas conocidas

### Verificación

Después de implementar el código relevante para la seguridad:

- [ ] `npm audit` no muestra vulnerabilidades críticas o altas
- [ ] No hay secretos en el código fuente o en el historial de git
- [ ] Todas las entradas de usuario validadas en los límites del sistema
- [ ] Autenticación y autorización verificadas en cada punto final protegido
- [ ] Cabeceras de seguridad presentes en respuesta (consultar con el navegador DevTools)
- [ ] Las respuestas de error no exponen detalles internos
- [ ] Tasa de limitación activa en los puntos finales de autenticación

## Original para cotejo

<details>
<summary>Comparar con el texto original íntegro</summary>

````text
---
name: security-and-hardening
description: Hardens code against vulnerabilities. Use when handling user input, authentication, data storage, or external integrations. Use when building any feature that accepts untrusted data, manages user sessions, or interacts with third-party services.
---

# Security and Hardening

## Overview

Security-first development practices for web applications. Treat every external input as hostile, every secret as sacred, and every authorization check as mandatory. Security isn't a phase — it's a constraint on every line of code that touches user data, authentication, or external systems.

## When to Use

- Building anything that accepts user input
- Implementing authentication or authorization
- Storing or transmitting sensitive data
- Integrating with external APIs or services
- Adding file uploads, webhooks, or callbacks
- Handling payment or PII data

## The Three-Tier Boundary System

### Always Do (No Exceptions)

- **Validate all external input** at the system boundary (API routes, form handlers)
- **Parameterize all database queries** — never concatenate user input into SQL
- **Encode output** to prevent XSS (use framework auto-escaping, don't bypass it)
- **Use HTTPS** for all external communication
- **Hash passwords** using the password policy below (never store plaintext)
- **Set security headers** (CSP, HSTS, X-Frame-Options, X-Content-Type-Options)
- **Use httpOnly, secure, sameSite cookies** for sessions
- **Run `npm audit`** (or equivalent) before every release

### Ask First (Requires Human Approval)

- Adding new authentication flows or changing auth logic
- Storing new categories of sensitive data (PII, payment info)
- Adding new external service integrations
- Changing CORS configuration
- Adding file upload handlers
- Modifying rate limiting or throttling
- Granting elevated permissions or roles

### Never Do

- **Never commit secrets** to version control (API keys, passwords, tokens)
- **Never log sensitive data** (passwords, tokens, full credit card numbers)
- **Never trust client-side validation** as a security boundary
- **Never disable security headers** for convenience
- **Never use `eval()` or `innerHTML`** with user-provided data
- **Never store sessions in client-accessible storage** (localStorage for auth tokens)
- **Never expose stack traces** or internal error details to users

## OWASP Top 10 Prevention

### 1. Injection (SQL, NoSQL, OS Command)

```typescript
// BAD: SQL injection via string concatenation
const query = `SELECT * FROM users WHERE id = '${userId}'`;

// GOOD: Parameterized query
const user = await db.query('SELECT * FROM users WHERE id = $1', [userId]);

// GOOD: ORM with parameterized input
const user = await prisma.user.findUnique({ where: { id: userId } });
```

### 2. Broken Authentication

Use a maintained password library with a unique random salt per password.
Follow [OWASP password storage guidance](https://cheatsheetseries.owasp.org/cheatsheets/Password_Storage_Cheat_Sheet.html)
and benchmark the policy under expected load.

- Prefer Argon2id with at least 19 MiB memory, two iterations and parallelism one.
- If unavailable, use scrypt with N = 2^17, r = 8 and p = 1 or a stronger supported configuration.
- Reserve bcrypt for legacy verification. Target cost 12 or higher for legacy writes,
  enforce the 72-byte input limit without silent truncation and upgrade hashes
  after successful verification.

```typescript
// Session management
app.use(session({
  secret: process.env.SESSION_SECRET,  // From environment, not code
  resave: false,
  saveUninitialized: false,
  cookie: {
    httpOnly: true,     // Not accessible via JavaScript
    secure: true,       // HTTPS only
    sameSite: 'lax',    // CSRF protection
    maxAge: 24 * 60 * 60 * 1000,  // 24 hours
  },
}));
```

### 3. Cross-Site Scripting (XSS)

```typescript
// BAD: Rendering user input as HTML
element.innerHTML = userInput;

// GOOD: Use framework auto-escaping (React does this by default)
return <div>{userInput}</div>;

// If you MUST render HTML, sanitize first
import DOMPurify from 'dompurify';
const clean = DOMPurify.sanitize(userInput);
```

### 4. Broken Access Control

```typescript
// Always check authorization, not just authentication
app.patch('/api/tasks/:id', authenticate, async (req, res) => {
  const task = await taskService.findById(req.params.id);

  // Check that the authenticated user owns this resource
  if (task.ownerId !== req.user.id) {
    return res.status(403).json({
      error: { code: 'FORBIDDEN', message: 'Not authorized to modify this task' }
    });
  }

  // Proceed with update
  const updated = await taskService.update(req.params.id, req.body);
  return res.json(updated);
});
```

### 5. Security Misconfiguration

```typescript
// Security headers (use helmet for Express)
import helmet from 'helmet';
app.use(helmet());

// Content Security Policy
app.use(helmet.contentSecurityPolicy({
  directives: {
    defaultSrc: ["'self'"],
    scriptSrc: ["'self'"],
    styleSrc: ["'self'", "'unsafe-inline'"],  // Tighten if possible
    imgSrc: ["'self'", 'data:', 'https:'],
    connectSrc: ["'self'"],
  },
}));

// CORS — restrict to known origins
app.use(cors({
  origin: process.env.ALLOWED_ORIGINS?.split(',') || 'http://localhost:3000',
  credentials: true,
}));
```

### 6. Sensitive Data Exposure

```typescript
// Never return sensitive fields in API responses
function sanitizeUser(user: UserRecord): PublicUser {
  const { passwordHash, resetToken, ...publicFields } = user;
  return publicFields;
}

// Use environment variables for secrets
const API_KEY = process.env.STRIPE_API_KEY;
if (!API_KEY) throw new Error('STRIPE_API_KEY not configured');
```

## Input Validation Patterns

### Schema Validation at Boundaries

```typescript
import { z } from 'zod';

const CreateTaskSchema = z.object({
  title: z.string().min(1).max(200).trim(),
  description: z.string().max(2000).optional(),
  priority: z.enum(['low', 'medium', 'high']).default('medium'),
  dueDate: z.string().datetime().optional(),
});

// Validate at the route handler
app.post('/api/tasks', async (req, res) => {
  const result = CreateTaskSchema.safeParse(req.body);
  if (!result.success) {
    return res.status(422).json({
      error: {
        code: 'VALIDATION_ERROR',
        message: 'Invalid input',
        details: result.error.flatten(),
      },
    });
  }
  // result.data is now typed and validated
  const task = await taskService.create(result.data);
  return res.status(201).json(task);
});
```

### File Upload Safety

```typescript
// Restrict file types and sizes
const ALLOWED_TYPES = ['image/jpeg', 'image/png', 'image/webp'];
const MAX_SIZE = 5 * 1024 * 1024; // 5MB

function validateUpload(file: UploadedFile) {
  if (!ALLOWED_TYPES.includes(file.mimetype)) {
    throw new ValidationError('File type not allowed');
  }
  if (file.size > MAX_SIZE) {
    throw new ValidationError('File too large (max 5MB)');
  }
  // Don't trust the file extension — check magic bytes if critical
}
```

## Triaging npm audit Results

Not all audit findings require immediate action. Use this decision tree:

```
npm audit reports a vulnerability
├── Severity: critical or high
│   ├── Is the vulnerable code reachable in your app?
│   │   ├── YES --> Fix immediately (update, patch, or replace the dependency)
│   │   └── NO (dev-only dep, unused code path) --> Fix soon, but not a blocker
│   └── Is a fix available?
│       ├── YES --> Update to the patched version
│       └── NO --> Check for workarounds, consider replacing the dependency, or add to allowlist with a review date
├── Severity: moderate
│   ├── Reachable in production? --> Fix in the next release cycle
│   └── Dev-only? --> Fix when convenient, track in backlog
└── Severity: low
    └── Track and fix during regular dependency updates
```

**Key questions:**
- Is the vulnerable function actually called in your code path?
- Is the dependency a runtime dependency or dev-only?
- Is the vulnerability exploitable given your deployment context (e.g., a server-side vulnerability in a client-only app)?

When you defer a fix, document the reason and set a review date.

## Rate Limiting

```typescript
import rateLimit from 'express-rate-limit';

// General API rate limit
app.use('/api/', rateLimit({
  windowMs: 15 * 60 * 1000, // 15 minutes
  max: 100,                   // 100 requests per window
  standardHeaders: true,
  legacyHeaders: false,
}));

// Stricter limit for auth endpoints
app.use('/api/auth/', rateLimit({
  windowMs: 15 * 60 * 1000,
  max: 10,  // 10 attempts per 15 minutes
}));
```

## Secrets Management

```
.env files:
  ├── .env.example  → Committed (template with placeholder values)
  ├── .env          → NOT committed (contains real secrets)
  └── .env.local    → NOT committed (local overrides)

.gitignore must include:
  .env
  .env.local
  .env.*.local
  *.pem
  *.key
```

**Always check before committing:**
```bash
# Check for accidentally staged secrets
git diff --cached | grep -i "password\|secret\|api_key\|token"
```

## Security Review Checklist

```markdown
### Authentication
- [ ] Password hashes meet the algorithm-specific policy above
- [ ] Session tokens are httpOnly, secure, sameSite
- [ ] Login has rate limiting
- [ ] Password reset tokens expire

### Authorization
- [ ] Every endpoint checks user permissions
- [ ] Users can only access their own resources
- [ ] Admin actions require admin role verification

### Input
- [ ] All user input validated at the boundary
- [ ] SQL queries are parameterized
- [ ] HTML output is encoded/escaped

### Data
- [ ] No secrets in code or version control
- [ ] Sensitive fields excluded from API responses
- [ ] PII encrypted at rest (if applicable)

### Infrastructure
- [ ] Security headers configured (CSP, HSTS, etc.)
- [ ] CORS restricted to known origins
- [ ] Dependencies audited for vulnerabilities
- [ ] Error messages don't expose internals
```

## Common Rationalizations

| Rationalization | Reality |
|---|---|
| "This is an internal tool, security doesn't matter" | Internal tools get compromised. Attackers target the weakest link. |
| "We'll add security later" | Security retrofitting is 10x harder than building it in. Add it now. |
| "No one would try to exploit this" | Automated scanners will find it. Security by obscurity is not security. |
| "The framework handles security" | Frameworks provide tools, not guarantees. You still need to use them correctly. |
| "It's just a prototype" | Prototypes become production. Security habits from day one. |

## Red Flags

- User input passed directly to database queries, shell commands, or HTML rendering
- Secrets in source code or commit history
- API endpoints without authentication or authorization checks
- Missing CORS configuration or wildcard (`*`) origins
- No rate limiting on authentication endpoints
- Stack traces or internal errors exposed to users
- Dependencies with known critical vulnerabilities

## Verification

After implementing security-relevant code:

- [ ] `npm audit` shows no critical or high vulnerabilities
- [ ] No secrets in source code or git history
- [ ] All user input validated at system boundaries
- [ ] Authentication and authorization checked on every protected endpoint
- [ ] Security headers present in response (check with browser DevTools)
- [ ] Error responses don't expose internal details
- [ ] Rate limiting active on auth endpoints
````

</details>

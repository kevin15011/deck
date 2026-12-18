# Comentarios de colaboración

**Cuándo usar este contenido** — Preparar mensajes para colaboradores sobre pull requests, incidencias o novedades del equipo.

[Índice de instrucciones](../README.md) · [Fuente](../../../crates/host/assets/session-skills.json) · [Licencia del paquete](../../../crates/host/assets/session-skills.LICENSE)

**Entrega bajo demanda.** La habilidad se carga por su identificador.

- Clave en el catálogo — `skills[name="comment-writer"].resources["SKILL.md"].text`
- SHA-256 — `e6d8428281711aedaf25e6319bf63b7024392a1f95b4df97f8e927e6df79d717`

## Traducción al español

> Traducción asistida por modelos locales. Para comprobar una condición o copiar un literal, consulte el original al final de la página.

**Descripción** — Redactar mensajes de colaboración para comentar pull requests, responder a incidencias e informar al equipo.

- `name` — `comment-writer`
- `license` — `Apache-2.0`
- `metadata` — `{"author": "gentleman-programming", "version": "1.0"}`



### Cuándo usar

Use esta habilidad para mensajes dirigidos a colaboradores. Excluya los comentarios dentro del código fuente.

Utilícelo para:

- GitHub PR o emitir comentarios.
- Revisar comentarios y solicitar cambios.
- Respuestas de mantenimiento.
- Actualizaciones de proyectos de Slack, Discord o async.

### Reglas de voz

| Artículo 5 | Requisito |
|------|-------------|
| Sea útil rápido | Comienza con el punto de acción. No recapitule todo el PR antes de la retroalimentación. |
| Sé cálido y directo | Suena como un compañero de equipo reflexivo, no un bot corporativo. |
| Mantenlo corto | Prefiere los párrafos cortos 1 a 3 o una lista de viñetas ajustada. |
| Explicar por qué | Da la razón técnica al pedir un cambio. |
| Evite los pile-ons | Comenta sobre el tema de mayor valor, no cada pequeña preferencia. |
| Coincidir con el idioma del hilo | Escribir en el lenguaje thread/user. Si escribe en español, use Rioplatense Spanish/voseo : `podés`, `tenés`, `fijate`, `dale` . |
| No hay guiones | Usa comas, puntos o paréntesis en su lugar. |

### Fórmula de comentarios

```text
<Direct observation or request>

<Why it matters, only if needed>

<Concrete next action>
```

### Ejemplos

#### Solicitar cambio

```markdown
Buenísimo el enfoque. Acá separación este cambio en otro commit porque mezcla la validación con el wiring de UI .

Eso le baja carga al reviewer y hace que el rollback sea más claro si falla la integración.
```

#### Aprobar con una nota

```markdown
Está bien encaminado y el alcance se encuentra rápido.

Dejo aprobado. Para el próximo PR, agrega el link al anterior y al siguiente así la cadena queda navegable.
```

#### Pide split

```markdown
Este PR supera el presupuesto de 400 líneas cambiadas, así que necesitamos dividirlo o justificar `size:exception` .

Mi sugerencia: primero fundación + tests, después integración, después docs. Así cada reseña tiene inicio y fin claros.
```

### Comandos

```bash
# Inspect a PR before writing review feedback
gh pr view <PR_NUMBER> --json title,body,additions,deletions,changedFiles
```

## Original para cotejo

<details>
<summary>Comparar con el texto original íntegro</summary>

````text
---
name: comment-writer
description: Draft collaboration messages for PR feedback, issue replies and team updates.
license: Apache-2.0
metadata:
  author: gentleman-programming
  version: "1.0"
---

## When to Use

Use for messages to collaborators. Skip inline source comments.

Use it for:

- GitHub PR or issue comments.
- Review feedback and requested changes.
- Maintainer replies.
- Slack, Discord, or async project updates.

## Voice Rules

| Rule | Requirement |
|------|-------------|
| Be useful fast | Start with the actionable point. Do not recap the whole PR before feedback. |
| Be warm and direct | Sound like a thoughtful teammate, not a corporate bot. |
| Keep it short | Prefer 1 to 3 short paragraphs or a tight bullet list. |
| Explain why | Give the technical reason when asking for a change. |
| Avoid pile-ons | Comment on the highest-value issue, not every tiny preference. |
| Match thread language | Write in the thread/user language. If writing in Spanish, use Rioplatense Spanish/voseo: `podés`, `tenés`, `fijate`, `dale`. |
| No em dashes | Use commas, periods, or parentheses instead. |

## Comment Formula

```text
<Direct observation or request>

<Why it matters, only if needed>

<Concrete next action>
```

## Examples

### Request change

```markdown
Buenísimo el enfoque. Acá separaría este cambio en otro commit porque mezcla la validación con el wiring de UI.

Eso le baja carga al reviewer y hace que el rollback sea más claro si falla la integración.
```

### Approve with a note

```markdown
Está bien encaminado y el scope se entiende rápido.

Dejo aprobado. Para el próximo PR, agregá el link al anterior y al siguiente así la cadena queda navegable.
```

### Ask for split

```markdown
Este PR supera el presupuesto de 400 líneas cambiadas, así que necesitamos dividirlo o justificar `size:exception`.

Mi sugerencia: primero foundation + tests, después integración, después docs. Así cada review tiene inicio y fin claros.
```

## Commands

```bash
# Inspect a PR before writing review feedback
gh pr view <PR_NUMBER> --json title,body,additions,deletions,changedFiles
```
````

</details>

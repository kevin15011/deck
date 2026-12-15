# Selección de habilidades del agente

**Cuándo usar este contenido** — Encontrar una habilidad disponible y pertinente cuando no esté claro su identificador o alcance.

[Índice de instrucciones](../README.md) · [Fuente](../../../crates/host/assets/session-skills.json) · [Licencia del paquete](../../../crates/host/assets/session-skills.LICENSE)

**Entrega bajo demanda.** La habilidad se carga por su identificador.

- Clave en el catálogo — `skills[name="using-agent-skills"].resources["SKILL.md"].text`
- SHA-256 — `d1c92de36c122193e53d20967970f1efaf7fa25911b8d04293508baedbe3c714`

## Traducción al español

> Para comprobar una condición o copiar un literal, consulte el original al final de la página.

**Descripción** — Encontrar una habilidad disponible y pertinente cuando no esté claro su identificador o alcance.

- `name` — `using-agent-skills`

## Cómo elegir una habilidad

Parta del resultado solicitado y de la tarea asignada en curso. Una respuesta factual rutinaria no requiere seguir un procedimiento de ciclo de vida. Respete las solicitudes explícitas de habilidades y los requisitos del rol.

1. Consulte el catálogo activo. En Deck, cargue un identificador conocido con `deck_skill_load` o busque por tema con `deck_skill_search`. En modo independiente, use las habilidades que ofrece el ejecutor.
2. Elija el conjunto mínimo que cambie una decisión o comprobación. Los metadatos describen las opciones y no conceden permisos. Verifique el identificador exacto antes de cargar la habilidad.
3. Abra los recursos de apoyo solo en el paso que los necesite. Use las rutas exactas de la lista. Algunos scripts del modo independiente pueden faltar entre los recursos de la sesión.
4. Si falta un procedimiento, siga las instrucciones del rol asignado. Informe si falta una capacidad necesaria y continúe con el trabajo que no dependa de ella dentro del alcance autorizado.

### Ejemplos

- Si queda pendiente una decisión importante, considere `interview-me`. Para comparar enfoques iniciales, considere `idea-refine`. Omita ambas si el cambio está claro.
- Para contratos del backend, busque `api-and-interface-design`. Para responsabilidades sobre el estado o contrapresión, busque `scalable-system-architecture`. Para planes de consulta, busque `database-design-and-optimization`.
- Ante un fallo sin explicación, busque `debugging-and-error-recovery`. Para decidir cómo verificar, busque `deck-verification`. Use `playwright-cli` solo si importa la interacción con el navegador y la herramienta está disponible.
- Para evaluar la calidad de una página, busque `web-quality-audit`. Para decisiones de publicación, busque `shipping-and-launch`. Ninguna de las dos se aplica de forma rutinaria después de implementar un cambio.

## Original para cotejo

<details>
<summary>Comparar con el texto original íntegro</summary>

```text
---
name: using-agent-skills
description: Find a relevant available skill when its ID or scope is unclear.
---

# Choosing a skill

Start with the requested outcome and the active assignment. A routine factual answer
needs no lifecycle procedure. Respect explicit skill requests and role requirements.

1. Check the active catalog. In Deck, load a known ID with `deck_skill_load` or
   search by topic with `deck_skill_search`. In standalone use the runner's exposed skills.
2. Select the smallest set that changes a decision or check. Metadata describes
   candidates and grants no permissions. Verify the exact ID before loading it.
3. Open supporting resources only for the step that needs them. Use exact listed
   paths. Standalone scripts may be absent from session resources.
4. If a procedure is missing, use the assigned role's guidance. Report a required
   capability gap and continue independent work within scope.

## Examples

- For a consequential unresolved choice, consider `interview-me`. For comparing
  early directions, consider `idea-refine`. Skip both for a clear change.
- For backend contracts, look for `api-and-interface-design`. For ownership or
  backpressure, look for `scalable-system-architecture`. For query plans, look for
  `database-design-and-optimization`.
- For an unexplained failure, look for `debugging-and-error-recovery`. For a
  verification decision, look for `deck-verification`. Use `playwright-cli` only
  when the browser interaction matters and that CLI is available.
- For page quality, look for `web-quality-audit`. For release decisions, look for
  `shipping-and-launch`. Neither is a routine follow-up to implementation.
```

</details>

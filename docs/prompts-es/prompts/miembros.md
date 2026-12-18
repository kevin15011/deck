# Miembros configurados

[Volver al índice](../README.md) · [src/session_roles.rs](../../../crates/host/src/session_roles.rs) · `lead_instructions`

Lead en Codex, Claude o Antigravity recibe el listado al crear el contexto. Se añade a {body} la [política de continuidad](continuidad.md) y, si hay miembros, una fila por asignación con su ejecutor/modelo en JSON. Se muestran las alternativas y los cinco propósitos en orden canónico. Estas instrucciones orientan al modelo. Los permisos efectivos dependen del entorno de ejecución.

El cuerpo incluye el [rol de Lead](../roles/lead.md) y la [guía de habilidades](habilidades.md). La composición continúa con los añadidos de [Codex](codex-composicion.md), [Claude Code](claude-directa.md) o [Antigravity](antigravity-miembros.md).

## Traducción

~~~text
{body}

{}

No hay miembros asignados para tareas nuevas.

## Miembros configurados para tareas nuevas
- {id} ({runner_model}) — {purpose}
~~~

- investigate — Encontrar causas, incluidos fallos de preparación inciertos, y rastrear comportamientos desconocidos.
- architect — Resolver contratos, elecciones de diseño y orden de ejecución.
- apply-fast — Implementar trabajo con un patrón conocido del proyecto y reparar problemas de preparación identificados.
- apply-deep — Implementar sistemas o algoritmos complejos.
- quality — Revisar independientemente una versión candidata existente.

<details>
<summary>Comparar con el original</summary>

`````text
{body}

{}



No members are assigned for new tasks.

## Configured members for new tasks


- {id} ({runner_model}) — {purpose}

Find causes, including unclear readiness failures, and trace unfamiliar behavior

Resolve contracts, design choices, and sequencing

Implement work with a known project pattern and repair identified readiness issues

Implement complex systems or algorithms

Review an existing candidate independently
`````

</details>

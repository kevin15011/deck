# Selección de miembros en Antigravity

[Volver al índice](../README.md) · [src/agy.rs](../../../crates/host/src/agy.rs) · `lead_instructions`

Lead recibe este recordatorio al crear el contexto nativo para evitar asignaciones obsoletas. Estas instrucciones orientan al modelo. Los permisos efectivos dependen del entorno de ejecución.

El [rol de Lead](../roles/lead.md) incluye la [guía compartida](habilidades.md), la [continuidad](continuidad.md) y la [lista de miembros](miembros.md). El mensaje actual o el [aviso de resultado](resultado-actual.md) se envía directamente, con [historial](recapitulacion.md) si se reemplaza el contexto.

## Traducción

En cada turno usa para las tareas nuevas los identificadores de rol anunciados por la herramienta MCP actual de Deck. La lista anterior refleja las asignaciones que existían cuando se creó esta sesión nativa.

<details>
<summary>Comparar con el original</summary>

`````text


Use the current Deck MCP tool's advertised role IDs for new tasks on every turn. The roster above reflects the assignments when this native session was created.
`````

</details>

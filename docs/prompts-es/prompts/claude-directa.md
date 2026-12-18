# Edición directa en Claude

[Volver al índice](../README.md) · [src/claude.rs](../../../crates/host/src/claude.rs) · `lead_instructions`

Lead recibe esta indicación tras el listado de miembros al iniciar Claude Code. Estas instrucciones orientan al modelo. Los permisos efectivos dependen del entorno de ejecución.

El [rol de Lead](../roles/lead.md) incluye la [guía compartida](habilidades.md), la [continuidad](continuidad.md) y la [lista de miembros](miembros.md). Al preparar las herramientas se añade según corresponda [YOLO](claude-yolo.md), [Bash](claude-bash.md) o [Bash no disponible](claude-sin-bash.md). El mensaje actual o el [aviso de resultado](resultado-actual.md) se envía directamente, con [historial](recapitulacion.md) si se reemplaza el contexto.

## Traducción

En la ruta Direct, usa Edit y Write nativos para editar el espacio de trabajo. Deck puede pedir al usuario que apruebe lecturas y búsquedas nativas.

<details>
<summary>Comparar con el original</summary>

`````text


On the Direct route, use native Edit and Write for workspace edits. Deck may ask the user to approve native reads and searches.
`````

</details>

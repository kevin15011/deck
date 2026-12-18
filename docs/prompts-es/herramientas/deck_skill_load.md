# Cargar una skill o un recurso

[Índice](../README.md) · [Fuente](../../../crates/host/src/session_skills.rs#L108) · `deck_skill_load`

**Destinatario** — Lead y especialistas, según el catálogo de herramientas que exponga el runner.

## Descripción que recibe el modelo

Carga explícitamente una habilidad del paquete o uno de los recursos de texto exactos a los que hace referencia. No busca en el sistema de archivos ni instala nada.

**Campos obligatorios** — `skill`

## Qué devuelve

Si se omite `resource`, se carga `SKILL.md`. La [respuesta](../../../crates/host/src/session_skills.rs#L198) contiene el texto en `content`, su origen, tamaño, huella SHA-256, versión e identificadores. La lista `available_resources` solo enumera rutas. La nota `delivery` indica que se entregó el contenido a ese intento concreto y que falta constatar si se siguieron sus instrucciones.

> Supplied to this exact live attempt; compliance is unproven

Para entregar el contenido, Deck [debe registrar la entrega](../../../crates/host/src/session_mcp.rs#L512). Si no puede hacerlo, la herramienta devuelve un error y el agente no recibe el texto.

<details>
<summary>Descripción original y esquema base de Deck</summary>

```json
{
  "name": "deck_skill_load",
  "description": "Explicitly load one packaged skill or one of its exact referenced text resources. No filesystem lookup or installation.",
  "inputSchema": {
    "type": "object",
    "additionalProperties": false,
    "properties": {
      "skill": {
        "type": "string",
        "maxLength": 128
      },
      "resource": {
        "type": "string",
        "maxLength": 256
      }
    },
    "required": [
      "skill"
    ]
  },
  "annotations": {
    "readOnlyHint": true,
    "destructiveHint": false,
    "openWorldHint": false
  }
}
```

</details>

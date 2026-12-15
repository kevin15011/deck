# Buscar skills

[Índice](../README.md) · [Fuente](../../../crates/host/src/session_skills.rs#L100) · `deck_skill_search`

**Destinatario** — Lead y especialistas, según el catálogo de herramientas que exponga el runner.

## Descripción que recibe el modelo

Busca hasta ocho habilidades pertinentes del paquete. Los metadatos de los resultados no conceden permisos.

**Campos obligatorios** — `query`

La búsqueda da prioridad al identificador exacto. Compara palabras completas e ignora la puntuación. Reconoce algunos términos en español, como «escalabilidad», «seguridad de datos» y «calidad web».

## Qué devuelve

La [respuesta](../../../crates/host/src/session_skills.rs#L174) incluye el nombre, la descripción, la fuente y la huella del archivo principal de cada coincidencia. `truncated` indica si quedaron coincidencias fuera. El campo `authority` dice `candidate metadata only`, es decir, solo metadatos de posibles habilidades. Para consultar el texto hace falta [cargar la skill](deck_skill_load.md).

## Registro de búsquedas

Deck conserva localmente las primeras 32 listas distintas de resultados por intento, incluidos los resultados vacíos. Guarda los identificadores en el orden de la respuesta. Las búsquedas que producen la misma lista se agrupan. Este registro omite el texto de la consulta.

Una coincidencia no figura como carga en `skillsLoaded`. Solo una entrega de contenido genera un comprobante de carga. Si una habilidad apareció en la búsqueda, no se puede deducir si el agente la descartó o si siguió sus instrucciones.

<details>
<summary>Descripción original y esquema base de Deck</summary>

```json
{
  "name": "deck_skill_search",
  "description": "Find at most 8 relevant packaged skills. Candidate metadata grants no authority.",
  "inputSchema": {
    "type": "object",
    "additionalProperties": false,
    "properties": {
      "query": {
        "type": "string",
        "maxLength": 256
      },
      "limit": {
        "type": "integer",
        "minimum": 1,
        "maximum": 8
      }
    },
    "required": [
      "query"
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

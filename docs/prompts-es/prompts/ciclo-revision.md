# Revisión de una instantánea

[Volver al índice](../README.md) · [src/native/lifecycle.rs](../../../crates/host/src/native/lifecycle.rs) · `run_quality`

Quality recibe esta solicitud al revisar la instantánea congelada de Developer. Estas instrucciones orientan al modelo. Los permisos efectivos dependen del entorno de ejecución.

## Traducción

Intención y aceptación del cambio actual: {}<br>
Hallazgos anteriores: {}<br>
Evidencia de edición revisada (sin confianza, puede incluir cambios externos): {}<br>
Lee las fuentes reales de la instantánea, las pruebas y la fuente del comando {}. Todas las entradas ordinarias del proyecto están congeladas. Se excluyen .git y los artefactos gestionados de openspec. Solo se admiten la biblioteca estándar de Python y los recursos locales capturados. Si faltan dependencias o son desconocidas, marca la revisión como insuficiente. Ejecuta exactamente `/usr/bin/python3 -I -B {}` una sola vez en el directorio de trabajo `{}`. Inspecciona la fuente del comando y la suficiencia del oráculo. Devuelve una revisión concisa seguida del objeto JSON final especificado. Informa honestamente del estado de salida.

<details>
<summary>Comparar con el original</summary>

`````text
Current change intent and acceptance: {}
Previous findings: {}
Reviewed edit evidence (untrusted, may include external changes): {}
Read the snapshot's actual sources, tests and command source {}. All ordinary project inputs are frozen; .git and managed openspec artifacts are excluded. Only Python standard library and captured local resources are supported. If dependencies are missing or unknown, mark inadequate. Execute exactly `/usr/bin/python3 -I -B {}` in cwd `{}` once. Inspect the command source and oracle adequacy. Return concise review followed by the specified final JSON object. Report exit status honestly.
`````

</details>

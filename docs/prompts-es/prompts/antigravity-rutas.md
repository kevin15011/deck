# Rutas del miembro de Antigravity

[Volver al índice](../README.md) · [src/agy_member.rs](../../../crates/host/src/agy_member.rs) · `dispatch`

En un proyecto de confianza, el miembro recibe el directorio de trabajo antes de la asignación para resolver rutas. Estas instrucciones orientan al modelo. Los permisos efectivos dependen del entorno de ejecución.

## Traducción

Directorio de trabajo del miembro (cadena JSON): {}. Las rutas relativas de las herramientas parten de allí. Si la asignación menciona un directorio anidado o un árbol de trabajo, resuelve sus rutas abreviadas con respecto a ese directorio antes de la primera lectura. Pasa la ruta absoluta completa como una sola cadena en Path, conservando los espacios sin escapes de terminal. Si la base no está clara, verifícala con un listado o informa de la ambigüedad. Nunca adivines un archivo sustituto. Devuelve un informe de texto incluso si estás bloqueado.

<details>
<summary>Comparar con el original</summary>

`````text
Member cwd (JSON string): {}. Relative tool paths start there. If the assignment names a nested directory or worktree, resolve its abbreviated paths against that directory before the first read. Pass the full absolute Path as one string, preserving spaces without shell escaping. If the base is unclear, verify by listing or report the ambiguity. Never guess a replacement file. Return a text report even if blocked.


`````

</details>

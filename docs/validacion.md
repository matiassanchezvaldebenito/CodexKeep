# Validación de CodexKeep

**Corte del 17 de diciembre de 2026.** Dos compilaciones de Rust completaron por separado ocho horas efectivas de lectura. Con una cuenta real se verificaron la creación de dos chats, el envío por cola y en modo directo, la interrupción y la recepción de una respuesta de Desktop en una ventana Win32 abierta.

La referencia 1.2 utiliza WPF y .NET 8. El híbrido sustituye la interfaz principal por Rust y Win32, pero conserva el motor de la referencia. El cliente nativo también implementa el motor en Rust. Ambos clientes consultan un proceso externo de Codex.

## Qué se comprobó

| Variante | Escenario | Resultado observado | Alcance |
| --- | --- | --- | --- |
| Nativa | Pruebas locales con Cargo | 143 aprobadas y seis de las siete pruebas de integración opcionales superadas en la última revisión | Incluyen aislamiento de perfiles, almacenamiento cifrado, marcas de lectura y conciliación de pendientes. Se omitió la prueba opcional que crea otro chat persistente. |
| Nativa | Selección de conversaciones | El selector Win32 encontró un hilo de ensayo por carpeta y verificó la misma conversación al seleccionarla. | Una cuenta real, sin envíos. La búsqueda por proyecto, los cambios de cuenta y las respuestas tardías se verificaron con datos simulados. |
| Nativa | Creación en carpeta | Dos chats nuevos conservaron el título y la carpeta. Una segunda conexión confirmó que ambos estaban vacíos. | Se utilizó una cuenta real y un espacio local de ensayo separado. Los cambios de identidad y los fallos de escritura se simularon. |
| Nativa | Repositorios por cuadro | La rama detectada desde la raíz de un repositorio real y desde una subcarpeta coincidió con `git branch --show-current`. | Se probaron con datos locales el cambio de cuenta, la persistencia de carpetas y los avisos por copia compartida. Los casos de worktree, submódulo y HEAD separado usan metadatos sintéticos. |
| Nativa | Revisión de la cola | Se consultaron la cola y los últimos turnos de un hilo de ensayo con un identificador ficticio ausente. | También se retiró un envío real de ensayo. Las respuestas incompletas y los cambios de cuenta se probaron con respuestas simuladas. |
| Nativa | Adjuntos | Una imagen sintética de dos colores se convirtió a PNG, se cifró localmente y se envió en modo directo. El modelo identificó ambos colores en orden. | El mapa de bits se generó en memoria. En pruebas locales se verificaron el clip, la selección múltiple y la recuperación de rutas. Alterar o intercambiar los archivos cifrados impidió su lectura. Se simuló la entrega de archivos mediante el mensaje de Windows `WM_DROPFILES`. El pegado de una captura y el arrastre desde el Explorador se comprobaron también en el paquete portátil. |
| Nativa | Respuesta progresiva | El servidor simulado produjo dos fragmentos antes de confirmar el inicio. El lector los unió en orden. Se comprobó por separado que el texto parcial desaparece al recibir el mismo mensaje en el historial. | En una prueba real se observaron fragmentos sucesivos en Win32. Queda pendiente comparar los tiempos de presentación en ambos clientes. |
| Nativa | Modo directo experimental | Un turno real terminó con la respuesta esperada. Desktop confirmó la interrupción del siguiente y el mismo hilo aceptó después la imagen. | La pérdida de la respuesta inicial y las solicitudes de aprobación se probaron con un servidor simulado. |
| Nativa | Seis perfiles con el mismo identificador de hilo | Cada botón de envío Win32 recibió dos clics. El motor preparó una solicitud por cuadro, rechazó el segundo intento y mostró dos actualizaciones parciales en el cuadro correcto después de reordenar. Al reabrir el espacio cifrado se recuperaron seis borradores. | Se simularon perfiles y respuestas. La prueba no envía solicitudes al servidor y comprueba el contenido del modelo y los contadores de los controles. |
| Nativa | Administración de cuentas | El espacio cifrado conservó borradores, orden y opciones de deshacer de otros perfiles al cambiar las cuentas y reabrirlo. | Se usaron perfiles simulados, carpetas locales y respuestas de identidad de prueba. Faltan el recorrido interactivo completo y dos cuentas reales simultáneas. |
| Nativa | Inicio desde el ejecutable | La ruta devuelta por Windows coincidió con la instalación de Codex utilizada en el ensayo. Se comprobó la versión incrustada en las propiedades del archivo. | La prueba opcional `registered_codex_matches_expected_installation` compara la ruta con `KEEP_TEST_CODEX` sin abrir un perfil. |
| Nativa | Paquete portátil | Dos directorios de salida produjeron el mismo SHA-256 del ZIP. Se verificaron los tres archivos y la huella del ejecutable extraído. | Se utilizó un mismo binario de confianza y se rechazaron una versión y una huella incorrectas. Falta verificar la instalación en otro equipo. |
| Nativa | Bandeja y diagnóstico | Se midieron la memoria y el tiempo de CPU del proceso de pruebas. El atajo elegido se recuperó tras reabrir el archivo cifrado. | Un icono temporal oculto se registró, recibió un evento y se retiró. Se simuló el aviso de reinicio de Explorer. Windows conservó el atajo previo ante un conflicto y liberó las combinaciones al cambiar, desactivar y cerrar. Se probó el atajo desde el menú de la bandeja. Queda pendiente el inicio de sesión en Windows. |
| Nativa | Copia y enlaces | Se verificaron los eventos del segundo cuadro, el texto Unicode multilínea y las reglas de aceptación de direcciones web. | Las pruebas de formato se ejecutan sin modificar el portapapeles ni abrir el navegador. |
| Nativa | Retirar y deshacer | En Win32 se retiraron los dos cuadros de ensayo y se restauraron desde la ventana vacía. Se comprobó la recuperación tras reiniciar con perfiles sintéticos. | Un lector simulado verificó que se omite el historial retirado. También se probaron envíos pendientes, un registro de retiros inválido y fallos de escritura. |
| Nativa | Arrastre y reapertura | Al mover un cuadro se conservaron el historial y el borrador del hilo. El editor reasignado quedó sin acciones de deshacer del hilo anterior. | Se simularon eventos de ratón en una ventana Win32. Al soltar dos archivos tras reordenar, solo el hilo de destino conservó ambos adjuntos tras deshacer y reabrir. Una prueba separada verificó el destino de los envíos y el orden tras reiniciar con dos perfiles sintéticos que comparten un identificador de hilo. |
| Nativa | Títulos y notas privadas | Los botones Win32 guardaron un título Unicode y una nota multilínea que se recuperaron tras reabrir el archivo cifrado. | Pruebas locales con diálogos ocultos y perfiles sintéticos. Se verificaron el aislamiento entre perfiles, la cancelación tras un error y la exclusión de estos campos en los parámetros de envío. |
| Nativa | Seis cuadros con una y dos cuentas simuladas | Dos controles Win32 aprobados sin cargar el runtime de .NET | La segunda cuenta es simulada. |
| Nativa | Lectura y reconexión con Codex | Se recuperaron 1, 2, 4 y 6 hilos con 8, 14, 26 y 34 mensajes respectivamente, sin cambios de historial ni CLR. | Se interrumpió el proceso hijo del ensayo. La cantidad de mensajes depende del historial elegido. |
| Nativa | Doble Enter y cola en una compilación instrumentada | Dos instrucciones, dos turnos completos. El cuadro vecino se mantuvo intacto y ambos borradores se recuperaron al reabrir. | Prueba de integración con una cuenta. El banco de envío no forma parte de la suite pública. |
| Nativa | Estabilidad de solo lectura | Ocho horas efectivas por compilación con seis controles y sin detectar CLR. | Se excluyeron una suspensión y la minimización de las ventanas. [Detalle de los ensayos](#estabilidad-del-cliente-nativo). |
| Híbrida | Controles locales | 46 aprobados | Incluyen borradores por cuadro, deshacer, cola, adjuntos por ruta, historial, rama del repositorio y recuperación tras reinicio. |
| Híbrida | Pausa nocturna durante la prueba visible | Tras 6 h 59 min efectivos hubo fallos de lectura y detección de controles. Se recuperaron los seis historiales y los seis controles. La prueba acumuló 24 alertas antes de reanudar el cómputo. | Las alertas cuentan muestras. La causa exacta de la pérdida de controles sigue abierta. |

Los resultados pertenecen a las corridas indicadas. La recuperación del historial muestra que los datos volvieron a estar disponibles. Para acreditar sincronización visual hay que observar el mismo turno en las dos ventanas abiertas.

## Continuidad con una cuenta real

Se instrumentó una copia de [ce344da](https://github.com/matiassanchezvaldebenito/CodexKeep/commit/ce344da09e738ea47c0725d5f511484b053e75e8) para observar dos hilos nuevos en carpetas distintas. El ensayo privado comprobó la identidad, la carpeta y el identificador de cada hilo antes de enviar. La suite pública conserva el requisito de un perfil separado para su prueba opcional de creación.

1. En el primer hilo, CodexKeep envió una instrucción por la cola. En el segundo usó el modo directo. Se rechazó un segundo intento de preparar cada envío. Desktop registró un turno completo por hilo.
2. El conector de Desktop inició otro turno en el primer hilo. El cuadro Win32 ya abierto incorporó la respuesta una sola vez. El segundo cuadro mantuvo sus dos mensajes. Desktop representó la instrucción como evento interno, por lo que este paso no prueba la visualización de un mensaje escrito en el editor.
3. En el segundo hilo se interrumpió un turno directo. Desktop informó `interrupted` con fecha de término. El envío posterior de la imagen se completó en ese mismo hilo. Al reabrir el espacio cifrado, ambos hilos tenían la cola vacía y ningún envío pendiente.

El 17 de diciembre se envió una instrucción desde el editor de Desktop. El historial de Codex registró un mensaje del usuario y una respuesta en un único turno completado. El observador Win32 permaneció abierto. El contador del primer cuadro pasó de tres a cuatro y después a cinco mensajes. El segundo permaneció en cinco. Una captura del cliente confirmó el texto de ambos mensajes en el primer cuadro.

La comparación usó los turnos del conector, el historial leído por Rust y los contadores de los controles Win32. No se midió el instante de presentación de los píxeles en ambas pantallas. Los identificadores, las rutas y los mensajes de la cuenta quedan fuera del repositorio.

### Envío desde la ventana nativa

En el ejecutable portátil de la segunda prueba de estabilidad se usaron dos hilos de ensayo de una misma cuenta.

- En el primer cuadro, Enter envió una instrucción por la cola de Codex. La ventana y el historial mostraron una sola respuesta. No se observó si Desktop actualizó la conversación abierta sin recargarla.
- En el segundo, el modo directo mostró avances hasta las líneas 37, 63, 94 y 119. El historial final contenía las 120 líneas numeradas en orden. Se restableció el envío por cola.
- Al intercambiar los cuadros por arrastre, cada historial acompañó a su encabezado. Tras cerrar el segundo cuadro, **Deshacer** restauró la conversación en su posición.

Un ensayo independiente con el motor Rust retiró un mensaje de la cola real tras comprobar los identificadores del cliente y de la entrada. El banco de pruebas omitió la pausa de revisión que ejecuta la interfaz y el motor rechazó la recuperación inicial. En una segunda ejecución se comprobó que la cola estaba vacía y que el hilo conservaba seis turnos. Tras activar la revisión se recuperó el texto exacto como borrador y se verificó al reabrir el espacio cifrado. No se repitió el envío.

### Actualización de Desktop con el hilo abierto

Una prueba con el motor Rust envió una instrucción por la cola de Codex mientras el usuario observaba la conversación abierta en Desktop. El usuario confirmó que la respuesta apareció sin recargar ni cambiar de hilo. El historial pasó de seis a siete turnos en esa conversación y se mantuvo en cuatro en la segunda. El envío anterior desde el editor Win32 y esta comprobación visual fueron ensayos separados.

La prueba de lectura de la revisión `b523534` usó los dos historiales reales en un espacio cifrado de ensayo. Un clic simulado sobre el primer historial dejó únicamente el segundo marcado como nuevo después de reabrir el espacio. Las pruebas locales cubren además dos perfiles sintéticos con el mismo identificador de conversación.

## Reproducir las pruebas locales

Usa Windows x64, PowerShell 7, Git, Rust estable con Cargo y destino MSVC x64, las herramientas de C++ de Visual Studio y el SDK de Windows. Abre cada bloque en la raíz de un clon Git. La primera compilación puede descargar dependencias. Estos bloques usan datos sintéticos y no envían mensajes a Codex.

### Cliente nativo

```powershell
./Rust/Next/build-engine.ps1
```

El [script de compilación](../Rust/Next/build-engine.ps1) ejecuta las pruebas de Cargo, compila en modo Release y lanza `--check-one` y `--check`. Comprueba que Cargo indique cero fallos y que ambas verificaciones informen `ok panes=6` y `clr=false`.

### Comparar el consumo de las interfaces

Además del entorno de Rust, instala el SDK de .NET 8 con escritorio de Windows para compilar la referencia WPF. Desde la raíz del repositorio, ejecuta los comandos en orden y detente si falla una compilación.

```powershell
$raiz = (Get-Location).Path
./Rust/Next/build-engine.ps1
if ((Get-Location).Path -ne $raiz) { throw 'Cambió la carpeta de trabajo' }
dotnet build ./Rust/Next/reference/MatrixVerification.csproj -c Release
./Rust/Next/compare-engine.ps1
```

La [comparación](../Rust/Next/compare-engine.ps1) alterna tres pares de procesos en el mismo equipo. Cada proceso crea una ventana fuera de pantalla con seis cuadros y carga 4, 12 y 24 turnos sintéticos por cuadro. Después espera tres segundos, desplaza un historial en 160 pasos y espera un segundo adicional. Los CSV quedan en `.tmp`. La referencia usa WPF con su modelo de vista y el cliente Rust carga los mensajes en los controles Win32. Ninguno inicia el servidor de Codex.

Medianas de tres ejecuciones por interfaz el 16 de diciembre de 2026.

| Medición | Rust y Win32 | WPF 1.2 |
| --- | ---: | ---: |
| Memoria residente | 13,42 MiB | 236,57 MiB |
| Memoria privada comprometida | 2,88 MiB | 176,09 MiB |
| CPU durante la pausa | 0 ms | 1 859 ms |
| CPU durante el desplazamiento | 172 ms | 4 172 ms |
| Tiempo transcurrido durante el desplazamiento | 6 012 ms | 5 857 ms |

El tiempo de CPU durante el desplazamiento varió entre 109 y 516 ms en Rust y entre 3 750 y 4 234 ms en WPF. La duración incluye las esperas programadas y depende de cómo Windows despache los temporizadores.

La memoria se mide al cargar 24 turnos por cuadro. El tiempo de CPU suma el trabajo de todos los hilos del proceso. El intervalo de pausa puede incluir trabajo pendiente de la carga. Una lectura de cero indica que el contador no registró un incremento. Estos resultados describen la interfaz en este equipo y excluyen la sincronización, el almacenamiento de conversaciones reales y el servidor externo.

### Medición del portátil con enlace estático

El 17 de diciembre se repitieron los tres pares con [96aab2f](https://github.com/matiassanchezvaldebenito/CodexKeep/commit/96aab2f806104d814c69c40209171e400368a012). Estas son las medianas con la misma carga sintética. La prueba de estabilidad se ejecutaba en otro proceso. Las diferencias entre días no se pueden atribuir únicamente al cambio de enlace.

| Medición | Rust y Win32 | WPF 1.2 |
| --- | ---: | ---: |
| Memoria residente | 18,50 MiB | 242,93 MiB |
| Memoria privada comprometida | 3,56 MiB | 179,32 MiB |
| CPU durante la pausa | 0 ms | 1 781 ms |
| CPU durante el desplazamiento | 78 ms | 4 313 ms |
| Tiempo transcurrido durante el desplazamiento | 5 859 ms | 5 726 ms |

### Cliente híbrido

Instala además el SDK de .NET 8 con escritorio de Windows. El primer comando prepara el motor 1.2 dentro del clon.

```powershell
dotnet publish CodexMatrix-1.2/CodexMatrix.csproj -c Release -o .tmp/matrix12-publish
if ($LASTEXITCODE) { throw 'No se pudo preparar el motor 1.2' }
Set-Location Rust/Next
./build.ps1
./verify.ps1
```

La [verificación](../Rust/Next/Host/Verify.cs) debe terminar con `FIN` y código de salida cero. Para explorar los seis cuadros de demostración, usa únicamente el modo `--offline` del híbrido.

### Tamaño y operaciones de entrada y salida

En Windows x64, el ejecutable portátil Rust de la revisión `e929a56` ocupó 902 144 bytes. Los cuatro archivos de la aplicación WPF 1.2 en Release sumaron 401 836 bytes sin símbolos de depuración ni el entorno compartido de .NET Desktop.

Se repitió tres veces la carga sintética de seis cuadros por implementación. La tabla muestra la mediana de los bytes transferidos por proceso según `GetProcessIoCounters` al terminar cada ejecución.

| Proceso | Lectura (bytes) | Escritura (bytes) |
| --- | ---: | ---: |
| Rust | 34 927 | 2 902 |
| Verificación WPF 1.2 | 1 016 974 | 364 331 |

Estos contadores incluyen operaciones sobre otros dispositivos y la escritura del CSV. El ensayo WPF guarda además el espacio de trabajo y el de Rust omite esa operación. Las cifras no miden tráfico físico de disco ni permiten estimar el ahorro durante una conversación real.

### Dependencias del paquete portátil

El ejecutable de `e929a56` importaba `VCRUNTIME140.dll`. Al enlazar el runtime de C de forma estática, el tamaño pasó a 997 888 bytes. La optimización durante el enlace y una unidad de generación de código redujeron el resultado a **927 744 bytes**. El script de compilación rechaza dependencias directas de las bibliotecas dinámicas de Visual C++ que comprueba con `dumpbin /DEPENDENTS`.

La compilación limpia pasó las 142 pruebas locales y los controles de seis cuadros con una y dos cuentas simuladas. Se generaron dos ZIP idénticos a partir del mismo ejecutable. La copia extraída completó el ensayo corto de lectura con seis hilos reales. El cambio de binario requiere un ensayo prolongado independiente.

## Prueba opcional del selector

En una consola de desarrollo de Visual Studio con Rust y el SDK de Windows, configura `KEEP_TEST_CODEX` con la ruta absoluta de `codex.exe` y `KEEP_TEST_THREAD` con el identificador de un hilo de ensayo reciente e inactivo en una carpeta dedicada. Desde `Rust/Next/engine`, ejecuta `cargo test --locked select_verified_test_thread_by_directory -- --ignored`. La prueba abre el selector fuera de pantalla, busca por carpeta y comprueba el hilo seleccionado con otra lectura. No inicia turnos. Los valores de estas variables son privados.

Con las mismas variables y el mismo hilo de ensayo, ejecuta `cargo test --locked inspect_test_queue_without_changes -- --ignored` para comprobar la lectura de la cola y el historial. Esta prueba no envía ni retira mensajes.

## Prueba opcional de creación de un chat de ensayo

Esta prueba opcional deja un chat vacío persistente y una carpeta temporal. Usa exclusivamente un perfil independiente de ensayo con sesión iniciada. Configura `KEEP_TEST_HOME` con la ruta absoluta de ese perfil, `KEEP_TEST_CODEX` con la ruta del ejecutable y `KEEP_TEST_CREATE` con el valor `1`. Desde `Rust/Next/engine`, ejecuta `cargo test --locked create_empty_test_chat -- --ignored`. El ensayo crea un chat, cierra el lector y verifica con otro proceso que conserva el título y sigue sin mensajes. Elimina las variables de ensayo de la consola al terminar.

## Estabilidad del cliente nativo

El 16 de diciembre de 2026 se ejecutaron dos pruebas visibles en el mismo equipo. Cada proceso leyó un conjunto distinto de seis hilos de ensayo inactivos. Los contadores son independientes. La segunda ejecución usó el ejecutable extraído del ZIP portátil.

| Revisión | Tiempo efectivo (ms) | Registros | SHA-256 del ejecutable |
| --- | ---: | ---: | --- |
| [d9329e3](https://github.com/matiassanchezvaldebenito/CodexKeep/commit/d9329e396d9228b9d3ebbb7a27b6aa5330780f14) | 28 801 635 | 938 | `25A6C37A178FBDD8858D38C181FAD4A492C8A9F60B211255E0F1170AC0A9156C` |
| [e929a56](https://github.com/matiassanchezvaldebenito/CodexKeep/commit/e929a561b8566fe4cf863588a5586a22bf881158) | 28 800 047 | 937 | `8FF4D715770B0CFE31CBD012F19C1708C1A869123C9D1A4C2F3EF2EF2369A9B5` |

Cada registro final indicó `done=true`, `state=ok`, `controls=6` y `clr=false`. Cada ejecución registró un intervalo excesivo coincidente con una suspensión de Windows y nueve registros con la ventana minimizada. Al restaurar las ventanas, ambas recuperaron el estado válido y reanudaron el cómputo. No se detectaron cambios en los historiales supervisados. El ensayo cubre lectura y recuperación. Los ensayos de entrega y sincronización con Desktop se documentan por separado.

En una muestra de 61 segundos de `e929a56` con ambas pruebas activas, la memoria residente media fue de 14,47 MiB para el cliente y 62,40 MiB para su proceso de Codex. El consumo medio de CPU fue del 0,05 % y del 3,86 % de un núcleo, respectivamente. Se tomaron 13 lecturas. Estos valores describen esa muestra y no representan el consumo máximo de la sesión.

### Seguimiento del 17 de diciembre

Los ensayos terminaron a las 14:00 de Chile por decisión de limitar la duración. Las tres ventanas leyeron los mismos seis hilos de ensayo en procesos independientes. Los intervalos se solapan y cada fila recoge la última muestra registrada antes del corte. Ninguna de estas ejecuciones alcanzó las ocho horas. El indicador `done` permaneció en `false`.

| Revisión | Tiempo efectivo (ms) | Registros | SHA-256 del ejecutable |
| --- | ---: | ---: | --- |
| `96aab2f` | 10 406 116 | 399 | `D79287B5F2327F0DFBD22ED4725B1344D1C1DE044F60B30ED3E11D28C15F0F1F` |
| `1f6d6c4` | 4 274 363 | 138 | `BFD83B963213F0C2A8DE06B2DB687C1759EF4CAB83FD14F3A563F5FFFE8E2260` |
| `b523534` | 3 896 885 | 126 | `EF81FADB43175230316F39589727C19B4F1EFD9B0B5294B4A1F730075072DA25` |

Los registros conservaron seis controles, historiales sin cambios y ausencia de CLR. En `96aab2f` se registraron 64 muestras consecutivas con la ventana minimizada. El contador permaneció en 566 894 ms durante la pausa y en la primera muestra tras restaurarla. El control verifica la visibilidad de los controles Win32 y sigue leyendo con la sesión bloqueada. No acredita que una persona observara la pantalla durante todo el intervalo.

En las 126 muestras del proceso nativo de `b523534`, la mediana de memoria residente fue de 19,31 MiB y la de memoria privada comprometida de 2,74 MiB. Entre la primera y la última muestra el proceso acumuló 1,83 segundos de CPU. Estas cifras excluyen el proceso externo de Codex. El ejecutable extraído pesaba 928 768 bytes. El SHA-256 del ZIP fue `18B13DF2C9890AC4D655F804CE0F44C3B7EBAEE7B71AB0DA0A9A7EB37B93D4C5`.

## Reproducir la integración de solo lectura

Sigue las [instrucciones del motor](../Rust/Next/engine/README.md) desde una carpeta de ensayo separada. Usa seis hilos de prueba distintos e inactivos, cada uno con una respuesta terminada. Mantén el archivo de entrada fuera del repositorio. Cada modo recibe primero la ubicación absoluta del ejecutable de Codex y después la del archivo privado de ensayo.

1. Ejecuta `--check-watch` para verificar la reconexión. El cliente detiene su propio proceso hijo de ensayo y comprueba que la siguiente lectura conserve el historial.
2. Ejecuta `--check-soak` para comprobar el mecanismo durante seis segundos.
3. Inicia `--soak` desde cero. Mantén la ventana visible y los hilos sin cambios. Comprueba que el [contador](../Rust/Next/engine/soak.rs) alcance al menos 28 800 000 ms activos, con `done=true`, `controls=6` y `clr=false`. Revisa también las pausas y errores intermedios.

La prueba prolongada excluye suspensiones, intervalos excesivos, minimización y muestras sin seis controles e historiales válidos. Alcanzar el tiempo objetivo no implica que toda la ejecución haya transcurrido sin incidencias.

## Comprobar el icono de la bandeja

Con una sesión interactiva de Windows y la consola de desarrollo configurada, ejecuta `cargo test --locked hidden_shell_icon_round_trip -- --ignored` desde `Rust/Next/engine`. La prueba registra un icono temporal oculto y dirige los eventos de ensayo a una ventana auxiliar. No reinicia Explorer, configura atajos ni cambia el inicio con Windows.

### Comprobar el registro de atajos

Desde la misma carpeta, ejecuta `cargo test --locked shortcut_registration_survives_conflict_and_releases_keys -- --ignored` en una sesión de Windows donde **Ctrl + Alt + M** y **Ctrl + Alt + X** estén libres. La prueba reserva ambas combinaciones de forma temporal. Usa un registro adicional en el hilo de prueba para provocar el conflicto. No genera pulsaciones ni modifica preferencias. Si otra aplicación ya usa una combinación, la comprobación falla sin quitarle su registro.

## Probar el protocolo directo sin una cuenta

Desde `Rust/Next/engine`, en el mismo entorno de compilación, ejecuta los siguientes comandos. El segundo inicia el [servidor simulado](../Rust/Next/engine/examples/writer_peer.rs) como proceso hijo. No uses un filtro de pruebas más amplio con `--ignored`, ya que otras pruebas opcionales requieren una sesión de ensayo real.

```powershell
cargo build --locked --example writer_peer
cargo test --locked direct_writer_over_stdio -- --ignored
```

## Integración con Windows

En la ventana interactiva de `e929a56` se eligió un archivo sintético mediante el selector de Windows. El nombre apareció solo en el cuadro de destino. Se quitó desde el menú del cuadro sin enviarlo.

Una copia de ensayo del módulo de inicio usó una clave temporal del registro en lugar de la ruta de inicio de Windows. Se comprobó la activación, el rechazo de un estado desactualizado, la conservación del valor de otra instalación y la desactivación. Se eliminó la clave temporal al terminar. El ensayo no modificó el inicio de sesión del usuario.

Un ensayo instrumentado comprobó que el botón de diagnóstico del encabezado generó un solo informe local con cero y dos cuadros, sin incluir el texto de los mensajes. Se comprobó el contenido antes de mostrar el diálogo. Para el pegado de imágenes, una prueba con un portapapeles simulado comprobó el destino de la captura y su recuperación tras verificar el perfil.

### Comprobación del paquete portátil `b523534`

Se abrió el ejecutable extraído del ZIP con un espacio cifrado de ensayo y dos conversaciones de una misma cuenta. Ambos cuadros mostraban **Respuesta nueva**. Al enfocar el primer editor, solo se retiró su aviso. Tras cerrar y volver a abrir la aplicación, los dos hilos conservaron sus últimas respuestas y el segundo mantuvo el aviso.

El botón de tres puntos del encabezado abrió **Diagnóstico local**. El diálogo separó la memoria y el tiempo de CPU del cliente de los del servidor de Codex. No mostró mensajes, rutas ni identificadores de los hilos.

En la comprobación manual, se pegó una captura con **Ctrl + V** en el primer editor y se arrastró un archivo desde el Explorador al segundo cuadro. Cada adjunto apareció solo en su destino. La prueba se limitó a la preparación de los mensajes. Desde el menú de la bandeja se eligió **Ctrl + Alt + M** y se confirmó que el atajo ocultó y volvió a mostrar la ventana.

## Criterios pendientes

Quedan pendientes el inicio automático al iniciar sesión en Windows y la prueba del paquete en otro equipo físico. La validación simultánea de dos cuentas reales y sus cuotas queda para una etapa posterior.

### Cómo reproducir las comprobaciones pendientes

1. **Segundo equipo físico.** En Windows x64, usa una sesión de ensayo con Codex disponible. Compara el SHA-256 del ZIP y del ejecutable extraído con los de la compilación evaluada. En PowerShell, ejecuta `.\CodexKeep.exe --demo`, comprueba los seis cuadros y cierra la ventana. Abre el ejecutable con doble clic y comprueba que puedes retomar un hilo de ensayo sin copiar datos del primer equipo.
2. **Inicio de sesión.** Con una sola cuenta predeterminada y sin `CODEX_HOME` personalizado, activa **Iniciar con Windows** desde la [bandeja](../Rust/Next/engine/README.md#bandeja-de-windows). Cierra la aplicación y vuelve a iniciar sesión en Windows. Comprueba que se abre una sola instancia y recupera el hilo. Desactiva la opción y repite el inicio de sesión para comprobar que ya no se abre.
3. **Dos cuentas.** [Añade la segunda cuenta de ensayo](../Rust/Next/engine/README.md#administrar-cuentas). Abre un hilo de cada una y compara la cuota de cada cuadro con la de su perfil. Deja borradores distintos sin enviarlos y reinicia el cliente. Cada borrador debe seguir en su cuenta e hilo originales.

Registra la versión de Windows, las huellas y el resultado de cada paso. Omite nombres de cuenta, rutas locales y contenido de las conversaciones.

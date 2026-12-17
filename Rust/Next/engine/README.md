# CodexKeep para Windows · Motor Rust

El ejecutable Win32 usa Rust, GDI, DPAPI y el proceso externo de Codex App Server. No requiere el runtime de .NET. Sigue en pruebas y conserva un perfil propio. La versión híbrida se conserva como referencia para comparar el comportamiento de ambas implementaciones.

## Compilar y comprobar

La compilación para MSVC x64 enlaza el runtime de C de forma estática. Ejecuta Cargo desde la carpeta del motor para que lea [.cargo/config.toml](.cargo/config.toml). El script de compilación comprueba las importaciones directas con `dumpbin /DEPENDENTS` antes de copiar el ejecutable. Si detecta dependencias dinámicas del runtime, revisa las variables de entorno que sustituyen las opciones de Cargo.

Desde Rust/Next, con PowerShell 7, Cargo, Rust MSVC x64, las herramientas de C++ de Visual Studio y el SDK de Windows, ejecuta ./build-engine.ps1. El script ejecuta pruebas locales y genera engine/target/release/CodexKeep.exe. Los argumentos --demo y --demo-multi abren ejemplos de una y dos cuentas con datos simulados. No envían mensajes.

### Paquete portátil de prueba

En PowerShell 7 x64, desde `Rust/Next`, ejecuta `./package-engine.ps1 -Build` para compilar y preparar el ZIP. Sin `-Build` se reutiliza el ejecutable local. Hazlo solo desde una copia de confianza. El script valida el formato Win32 x64, la ausencia de encabezado CLR y los dos escenarios con datos simulados.

La salida predeterminada está en `.tmp/portable` en la raíz del proyecto. El ZIP contiene únicamente el ejecutable, la guía y las sumas SHA-256. Compara la suma del ZIP con el archivo contiguo mediante `Get-FileHash`. El paquete carece de firma. El script contrasta la versión de Cargo con la que muestra Windows en **Propiedades → Detalles**. La huella identifica el binario exacto.

Para repetir el empaquetado con la misma versión y los mismos bytes, usa estas órdenes en la misma sesión.

```powershell
$a = ./package-engine.ps1
$b = ./package-engine.ps1 -ExpectedVersion $a.Version -ExpectedSha256 $a.ExeSha256 -OutputDirectory ../../.tmp/second
$a.ZipSha256 -eq $b.ZipSha256
```

Extrae el ZIP en una carpeta de confianza y ejecuta `.\CodexKeep.exe --demo` para explorar los ejemplos. El modo interactivo requiere la instalación externa de Codex y comparte el espacio cifrado local del usuario. Desactiva el inicio con Windows antes de retirar la aplicación.

## Espacio de trabajo con envíos reales

Abre `CodexKeep.exe` con un doble clic y la sesión de Codex iniciada. También puedes ejecutar `./Start-CodexKeep.ps1` desde `Rust/Next`. Windows proporciona la ruta del paquete de Codex registrado para el usuario actual. El cliente omite los paquetes de desarrollo y no busca ejecutables en la carpeta actual ni en `PATH`. Si usas una instalación distinta, indica la ruta completa de confianza con `.\CodexKeep.exe --keep "C:\Ruta\codex.exe"`. Al iniciar sin datos previos se verifica la cuenta predeterminada y se crea un espacio vacío para ese usuario y espacio de trabajo. Pulsa **Añadir el primer chat** o **Añadir chat**. Elige un perfil configurado y selecciona un hilo reciente. También puedes escribir el título, el nombre del proyecto o una ruta absoluta de carpeta. Confirma con **Añadir** o con un doble clic.

Se muestra una primera página de conversaciones recientes. Cada búsqueda consulta hasta ocho páginas de hilos entre todos los proyectos y devuelve hasta 60 coincidencias. Al cerrar el selector se deja terminar la consulta en curso y se omiten las páginas restantes. Al seleccionar un resultado, comprueba su carpeta antes de añadirlo. Espera a que se cargue el historial para enviar el primer mensaje. La búsqueda por proyecto depende de que el servidor local admita el catálogo de proyectos. Si la cuenta cambia o el hilo no se puede verificar, la aplicación no incorpora la selección.

### Crear un chat en una carpeta

En **Añadir chat**, comprueba la cuenta y pulsa **Nuevo chat en carpeta…**. Elige una carpeta existente. Al confirmar la carpeta se crea una conversación persistente en Codex con un título basado en el nombre de esa carpeta. Cancelar el selector de Windows deja el espacio intacto. La creación no envía mensajes.

Si se interrumpe la operación, busca primero el chat por carpeta en Codex. Puede haberse creado aunque CodexKeep no haya podido incorporarlo. La aplicación no repite la creación automáticamente.

### Respuestas sin leer

**Respuesta nueva** indica que el último turno terminó con una respuesta visible. Pulsa el historial o enfoca el editor para marcarla como leída. La marca se guarda por cuenta e hilo en el espacio cifrado local. No modifica el estado de lectura en Codex Desktop.

### Bandeja de Windows

En el modo interactivo, haz doble clic en el icono para volver a la ventana. Con el botón derecho puedes ocultarla, elegir un atajo global o consultar **Diagnóstico local**. El atajo empieza desactivado y la elección se guarda en el espacio cifrado. También puedes abrir **Diagnóstico local** desde los tres puntos del encabezado, incluso sin chats abiertos. El diagnóstico muestra memoria actual y tiempo acumulado de CPU de la aplicación y de cada servidor de Codex, sin guardar un registro.

Si cierras durante un envío, la aplicación puede permanecer en la bandeja hasta que se confirme el resultado. Si vuelves a mostrarla, se cancela el cierre pendiente. Los avisos de respuesta omiten el contenido del chat y dependen de la configuración de Windows.

**Iniciar con Windows** aparece para una única cuenta predeterminada, sin `CODEX_HOME` personalizado, si ambas rutas son locales y compatibles. Al activarlo se guarda la ruta de CodexKeep y, si usas una instalación distinta del paquete registrado, también la de Codex en `HKCU\Software\Microsoft\Windows\CurrentVersion\Run` bajo `CodexKeepNative`. Desactívalo antes de mover la aplicación o cambiar la ruta de Codex. Si la entrada apunta a otra instalación, el menú la omite.

### Administrar cuentas

Desde el menú de la bandeja, selecciona **Añadir cuenta…** y elige una carpeta local de confianza que ya funcione como `CODEX_HOME` con sesión iniciada. Si activaste el inicio con Windows, desactívalo antes de añadir otra cuenta. CodexKeep verifica la identidad, muestra la carpeta y solicita confirmación para guardar y reiniciar. Una cuenta nueva empieza sin cuadros.

Se admiten hasta seis perfiles y seis cuadros visibles en total. Con una cuenta, la cuota aparece en la cabecera. Con varias, cada cuadro muestra la cuota de su cuenta. Si una carpeta deja de estar disponible, se interrumpe la lectura de ese perfil hasta recuperar el acceso.

Para retirar una cuenta, cierra primero sus cuadros y elige **Retirar cuenta** en la bandeja. El reinicio quita esos cuadros de la lista de deshacer. Los borradores y las notas se conservan cifrados para la misma identidad y el mismo hilo. La sesión de Codex sigue abierta. Debe quedar al menos una cuenta y no puede haber envíos pendientes de resolución.

### Importación inicial opcional

Para abrir un conjunto predefinido en la primera ejecución, prepara un archivo JSON privado fuera del repositorio con un arreglo de uno a seis identificadores de hilos dedicados a ensayos. Para varias cuentas, usa en su lugar el arreglo de perfiles descrito al final. El archivo no debe contener contraseñas ni tokens. La importación verifica la identidad y la existencia de los hilos. Los identificadores del archivo de entrada siguen siendo privados y la aplicación no modifica ese archivo.

Desde `Rust/Next`, ejecuta `./Start-CodexKeep.ps1 -Import <ruta-del-archivo>`. Puedes importar si abriste la aplicación y conservas intacto el espacio vacío inicial. Retirar todos los cuadros de un espacio usado no habilita otra importación. Para volver a abrirlo ejecuta `./Start-CodexKeep.ps1` sin argumentos.

### Adjuntos

Pulsa el clip, arrastra archivos sobre un cuadro o pega una imagen o una selección de archivos en el editor. El menú del cuadro permite quitar cada adjunto por separado. Si dos archivos comparten nombre, revisa su ruta antes de enviar. Puedes enviar solo adjuntos.

- Las imágenes PNG, JPEG, GIF y WebP seleccionadas en disco se entregan a Codex por ruta local. Para otros archivos, CodexKeep añade la ruta al texto del mensaje. El contenido de un documento no se incorpora automáticamente.
- El borrador conserva referencias a los originales. Si el archivo cambia, Codex puede leer la versión nueva. Si falta, vuelve a seleccionarlo o quítalo. Se admiten archivos locales normales en directorios sin enlaces ni uniones.
- Al pegar una imagen, CodexKeep convierte el mapa de bits de Windows en PNG. La conversión puede perder transparencia. El archivo local se cifra con DPAPI y se descifra en memoria para enviarlo. La conversión admite hasta 16 777 216 píxeles y hasta 64 MiB de capturas cifradas por mensaje. Se pueden pegar hasta 64 archivos por operación.

### Envíos

Enter envía el mensaje y sus adjuntos y Mayús + Enter inserta una línea. El turno puede consumir cuota y ejecutar herramientas en Codex. Cada cuadro admite un envío pendiente y una instrucción adicional en cola. Mientras se procesa el primero, escribe el segundo y pulsa Enter. Puedes seguir escribiendo otro borrador. Para retirar el segundo antes de su envío usa Recuperar mensaje en cola. La cola de Desktop necesita que la cuenta correspondiente esté activa. En el perfil predeterminado, si el mensaje permanece en cola, CodexKeep intenta abrir el mismo hilo en Desktop. Para perfiles con directorio propio no se abre el enlace global de Windows porque ese enlace no permite seleccionar la cuenta. Abre el hilo desde la sesión correspondiente.

### Modo directo experimental

Por defecto, los mensajes van a la cola de Codex. Para enviar desde el propio cliente, elige **Usar modo directo…** en el menú de un cuadro sin mensajes pendientes. El cambio afecta solo a ese hilo y a esa cuenta durante la sesión. Puedes volver a la cola desde el mismo menú. El modo directo requiere un hilo disponible, una cola vacía y una política compatible. Si falla la comprobación previa, el mensaje vuelve al borrador.

Mientras el turno está en curso, el cuadro muestra una vista previa del último mensaje del asistente. Se actualiza como máximo una vez por ciclo de 300 ms y conserva hasta 64 KiB de texto en memoria. El historial de Codex sustituye esa vista previa al recibir el mismo mensaje. El texto parcial no confirma la entrega ni libera la instrucción en cola.

**Detener turno directo…** solicita la interrupción del turno iniciado por CodexKeep en esa conexión. La instrucción adicional vuelve al borrador. Espera la confirmación antes de volver a enviar. Si se pierde la conexión, comprueba el historial real en Codex antes de recuperar el pendiente con **Revisar envío**.

Las solicitudes de ejecución compatibles muestran la carpeta y el comando. Lee el comando completo antes de permitirlo una vez. Enter, Escape, cerrar el diálogo o dejar que caduque la solicitud la rechazan. El cliente no concede permisos de sesión. Usa la cola de Codex si necesitas otros tipos de autorización.

### Revisar o retirar un envío de la cola

Para recuperar la instrucción que todavía espera en CodexKeep, usa **Recuperar mensaje en cola**. Para retirar un mensaje que ya se envió a la cola de Codex, abre **Retirar de la cola de Codex…** y confirma. El cliente consulta la cuenta, el hilo y los identificadores del envío antes de solicitar el retiro. Si el turno ya empezó, detenlo desde Codex.

**Revisar envío** consulta la cola sin modificarla. Si el mensaje sigue allí, no se puede recuperar como borrador hasta retirarlo. Si ya no figura en la cola, comprueba el historial antes de confirmar la recuperación manual. Un mensaje ausente de la cola puede haberse ejecutado. Recuperarlo no lo vuelve a enviar.

## Copiar y abrir enlaces

En el historial de un cuadro, selecciona texto con el ratón y pulsa **Ctrl+C**. **Ctrl+A** selecciona todo el historial cargado del cuadro activo. La copia utiliza el portapapeles de Windows.

Al pulsar un enlace web compatible, se muestra la dirección de destino para que puedas comprobarla. La respuesta predeterminada es **No**. Solo se abre el navegador si confirmas.

## Orden de los cuadros

En el modo interactivo, arrastra el encabezado de un cuadro y suéltalo sobre otro para moverlo a esa posición. Al volver a abrir CodexKeep se conserva el orden. Cada hilo mantiene su cuenta, historial, borrador, nota y cola. Si no se puede guardar el cambio, la distribución anterior se conserva.

## Retirar y recuperar cuadros

La **×** del encabezado retira el cuadro de la ventana y conserva la conversación de Codex. **Deshacer** recupera hasta 20 cuadros retirados en orden inverso, incluso al reabrir CodexKeep con la ventana vacía. Se conservan el borrador, el título y la nota de cada hilo. Si hay una instrucción pendiente, en cola o de entrega incierta, resuelve su estado antes de retirar el cuadro.

Al procesar el retiro, el lector deja de consultar el historial de ese hilo. Una lectura ya iniciada puede terminar. El perfil sigue verificando la cuenta y la cuota. Al restaurar el cuadro se vuelve a solicitar el historial reciente.

## Repositorios por cuadro

El encabezado muestra el repositorio y su rama cuando detecta una copia local de Git en la carpeta del chat o en sus directorios superiores. Si dos cuadros visibles usan la misma copia de trabajo, el color de la línea cambia para advertir de posibles ediciones simultáneas. Las copias independientes creadas con Git worktree se distinguen por su directorio raíz. Un envío pendiente ocupa temporalmente esa línea.

En el menú del cuadro, abre **Repositorios** para añadir carpetas o quitar una de la lista. **Detección automática** vuelve a usar la carpeta del chat. Cambiar esta lista solo afecta al indicador local. El directorio de ejecución de Codex se conserva.

La consulta se actualiza aproximadamente cada 15 segundos. Una rama sin commits muestra su nombre. Si HEAD apunta a un commit concreto, el indicador muestra **Sin rama** y siete caracteres del identificador. Una carpeta manual sin metadatos compatibles muestra **No disponible**. Se excluyen las rutas de red, enlaces, uniones de directorios y directorios Git personalizados.

## Títulos y notas locales

En el menú de cada cuadro, **Renombrar** cambia el título solo en CodexKeep. Para volver al nombre de origen deja el campo vacío y guarda. El título admite una línea de hasta 140 unidades UTF-16.

**Nota privada** abre un editor multilínea. Pulsa **Guardar** para conservarla o **Cancelar** para descartar los cambios. Una nota vacía elimina la anterior. El indicador **Nota** permite volver a abrirla. El texto de la nota y el título local se mantienen separados del borrador y de la solicitud de envío. Si cambia la identidad de la cuenta, se cierra el editor y se descartan los cambios sin guardar.

## Protección y límites

El almacenamiento local usa Windows DPAPI para el usuario actual en %LOCALAPPDATA%/CodexKeep/Native. Guarda la configuración, el orden de los cuadros, los retiros recientes, títulos locales, notas privadas, borradores y envíos pendientes. Las claves incluyen usuario de Codex, espacio de trabajo e hilo. Las credenciales y el historial permanecen bajo control de Codex. Los perfiles de la 1.2 y del híbrido permanecen separados. No hay importación automática de esos perfiles.

Los cambios de borrador se guardan cada 300 ms si hay cambios y al cerrar normalmente. Antes de solicitar un envío se confirma el guardado cifrado mediante sustitución atómica. Un fallo de guardado bloquea el envío. Si se desconoce el resultado se conserva el pendiente sin reenvío automático. Se busca el identificador del mensaje en los últimos cuatro turnos. Si Codex lo omite, solo se acepta una coincidencia exacta y única posterior al turno de referencia cuando se confirmó la entrada en la cola. En caso de duda revisa el hilo en Codex. Si queda un envío ambiguo, selecciona Revisar envío. Puedes abrir el hilo en el perfil predeterminado o recuperar el texto y los adjuntos en el borrador tras comprobarlo. Recuperar no envía nada. Revisa el texto completo antes de pulsar Enter.

La instrucción adicional solo se libera si el último turno coincide con el pendiente y está completado. Una interrupción provisional sin fecha de término mantiene la espera. Tras reiniciar, perder conexión o detectar un fallo, la aplicación devuelve la instrucción al borrador por delante del texto que estabas escribiendo. No cambia de cuenta para enviarla.

El modo directo y la interrupción se han comprobado con un servidor simulado. La validación con múltiples cuentas reales sigue pendiente. Las vistas de demostración y los modos de lectura no envían mensajes.

La comprobación opcional --check-live requiere dos argumentos adicionales, la ruta absoluta de codex.exe y la de un archivo privado con seis identificadores de hilos de ensayo distintos, uno por línea. Solo realiza una consulta de cuota y lee hasta cuatro turnos recientes por hilo. Ejecuta desde una carpeta de prueba. check.log contiene contadores y estado de la comprobación. No incluir el archivo de identificadores en Git.

Se muestra el porcentaje disponible de las ventanas vigentes comunicado por Codex. Si falta una cuota válida, se indica que no hay datos. Con una cuenta se muestra arriba a la derecha. La demostración de dos cuentas repite la cuota del propietario en cada cuadro. Los ejemplos de demostración son estáticos. La cuota general puede diferir de límites específicos por modelo.

## Lectura continua en el piloto

El modo --watch recibe la ruta absoluta de codex.exe y un archivo privado con un identificador de ensayo por línea. Admite en total entre uno y seis cuadros. La sesión del proceso queda vinculada al usuario y espacio de trabajo que identifica Codex en la primera lectura. La asociación automática dura hasta cerrar el piloto. El modo --check-watch ejercita la misma ventana fuera de pantalla, interrumpe exclusivamente su proceso hijo de ensayo y comprueba la recuperación del historial y la lectura siguiente. Usar solo con hilos de ensayo inactivos.

Para perfiles ya autenticados, --watch-profiles recibe la ruta absoluta de codex.exe y la de un JSON privado fuera del repositorio. Se espera un arreglo de objetos con home (directorio absoluto del perfil), userId, chatgptAccountId y threads (lista de identificadores). No guardar credenciales en ese archivo. No se han validado dos sesiones reales. El programa no inicia sesión ni copia credenciales. Asigna CODEX_HOME al hijo correspondiente, evita directorios e identidades repetidos y comprueba la identidad antes y después de leer cada grupo de hilos. El archivo contiene metadatos sensibles. No se incluye en la copia pública.

Cada perfil tiene un lector independiente. Consulta inicialmente hasta cuatro turnos por cuadro aproximadamente cada tres segundos. En el modo interactivo, si Codex indica que quedan turnos anteriores, pulsa **Más** o **Cargar anteriores**. La ventana de ese cuadro crece en bloques de ocho hasta un máximo de 25 turnos durante la sesión. La conciliación de envíos sigue usando solo los últimos cuatro. La cuota se consulta como máximo una vez por minuto durante una sesión estable. La desconexión conserva el historial previo y espacia los reintentos hasta 30 s. Un cambio de identidad oculta los mensajes y la cuota de ese perfil. La consulta no modifica la sesión del escritorio. Los modos --watch y --watch-profiles no procesan envíos. Falta validar la lectura simultánea con dos cuentas independientes.


## Ensayo de estabilidad de solo lectura

CodexKeep.exe --soak <ruta-absoluta-codex.exe> <archivo-privado-de-seis-hilos> abre una ventana visible durante ocho horas efectivas. Usa seis hilos de ensayo con consultas y respuestas terminadas y déjalos inactivos. Ejecuta desde una carpeta local de prueba con permiso de escritura. El archivo keep-soak-<pid>.log guarda tiempos y estados sin textos ni identificadores de chat. Cada ejecución comienza desde cero. Solo done=true acredita que alcanzó el tiempo objetivo de ese modo. Revisa también las pausas y alertas.

Solo cuentan intervalos consecutivos con lecturas correctas, los seis historiales iguales a la primera lectura válida y los seis editores visibles. Minimizar, perder la identidad o la conexión, o pasar más de un minuto entre muestras interrumpe el cómputo. La variante --check-soak usa la misma validación fuera de pantalla durante seis segundos para comprobar el mecanismo. No acredita las ocho horas.

# CodexKeep para Windows · Motor Rust

El ejecutable Win32 usa Rust, GDI, DPAPI y el proceso externo de Codex App Server. No requiere el runtime de .NET. Sigue en pruebas y conserva un perfil propio. La aplicación híbrida ofrece funciones adicionales.

## Compilar y comprobar

Desde Rust/Next, con PowerShell 7, Cargo, Rust MSVC x64, las herramientas de C++ de Visual Studio y el SDK de Windows, ejecuta ./build-engine.ps1. El script ejecuta pruebas locales y genera engine/target/release/CodexKeep.exe. Los argumentos --demo y --demo-multi abren ejemplos de una y dos cuentas con datos simulados. No envían mensajes.

## Espacio de trabajo con envíos reales

Para probar con la cuenta actual utiliza un archivo JSON privado fuera del repositorio con un arreglo de uno a seis identificadores de hilos dedicados a ensayos. Para varias cuentas, usa en su lugar el arreglo de perfiles descrito al final. El archivo no debe contener contraseñas ni tokens. La importación verifica la identidad y la existencia de los hilos. Los identificadores del archivo de entrada siguen siendo privados y la aplicación no modifica ese archivo.

Desde Rust/Next, en la primera apertura ejecuta ./Start-CodexKeep.ps1 -Import <ruta-del-archivo>. Para volver a abrir usa ./Start-CodexKeep.ps1 sin argumentos. Equivale a iniciar CodexKeep.exe --keep con la ruta absoluta de codex.exe y, solo la primera vez, el archivo de importación. La aplicación rechaza una segunda importación sobre los datos existentes.

Enter envía texto real y Mayús + Enter inserta una línea. El turno puede consumir cuota y ejecutar herramientas en Codex. Cada cuadro admite un envío pendiente y una instrucción adicional en cola. Mientras se procesa el primero, escribe el segundo y pulsa Enter. Puedes seguir escribiendo otro borrador. Para retirar el segundo antes de su envío usa Recuperar mensaje en cola. La cola de Desktop necesita que la cuenta correspondiente esté activa. En el perfil predeterminado, si el mensaje permanece en cola, CodexKeep intenta abrir el mismo hilo en Desktop. Para perfiles con directorio propio no se abre el enlace global de Windows porque ese enlace no permite seleccionar la cuenta. Abre el hilo desde la sesión correspondiente.

## Orden de los cuadros

En el modo interactivo, arrastra el encabezado de un cuadro y suéltalo sobre otro para moverlo a esa posición. Al volver a abrir CodexKeep se conserva el orden. Cada hilo mantiene su cuenta, historial, borrador, nota y cola. Si no se puede guardar el cambio, la distribución anterior se conserva.

## Retirar y recuperar cuadros

La **×** del encabezado retira el cuadro de la ventana y conserva la conversación de Codex. **Deshacer** recupera los cuadros en orden inverso, incluso al reabrir CodexKeep con la ventana vacía. Se conservan el borrador, el título y la nota de cada hilo. Si hay una instrucción pendiente, en cola o de entrega incierta, resuelve su estado antes de retirar el cuadro.

Al procesar el retiro, el lector deja de consultar el historial de ese hilo. Una lectura ya iniciada puede terminar. El perfil sigue verificando la cuenta y la cuota. Al restaurar el cuadro se vuelve a solicitar el historial reciente.

## Títulos y notas locales

En el menú de cada cuadro, **Renombrar** cambia el título solo en CodexKeep. Para volver al nombre de origen deja el campo vacío y guarda. El título admite una línea de hasta 140 unidades UTF-16.

**Nota privada** abre un editor multilínea. Pulsa **Guardar** para conservarla o **Cancelar** para descartar los cambios. Una nota vacía elimina la anterior. El indicador **Nota** permite volver a abrirla. El texto de la nota y el título local se mantienen separados del borrador y de la solicitud de envío. Si cambia la identidad de la cuenta, se cierra el editor y se descartan los cambios sin guardar.

## Protección y límites

El almacenamiento local usa Windows DPAPI para el usuario actual en %LOCALAPPDATA%/CodexKeep/Native. Guarda la configuración, el orden de los cuadros, los retiros recientes, títulos locales, notas privadas, borradores y envíos pendientes. Las claves incluyen usuario de Codex, espacio de trabajo e hilo. Las credenciales y el historial permanecen bajo control de Codex. Los perfiles de la 1.2 y del híbrido permanecen separados. No hay importación automática de esos perfiles.

Los cambios de borrador se guardan cada 300 ms si hay cambios y al cerrar normalmente. Antes de solicitar un envío se confirma el guardado cifrado mediante sustitución atómica. Un fallo de guardado bloquea el envío. Si se desconoce el resultado se conserva el pendiente sin reenvío automático. Se busca el identificador del mensaje en los últimos cuatro turnos. Si Codex lo omite, solo se acepta una coincidencia exacta y única posterior al turno de referencia cuando se confirmó la entrada en la cola. En caso de duda revisa el hilo en Codex. Si queda un envío ambiguo, selecciona Revisar envío. Puedes abrir el hilo en el perfil predeterminado o recuperar el texto en el borrador tras comprobarlo. Recuperar no envía nada. Revisa el texto completo antes de pulsar Enter.

La instrucción adicional solo se libera si el último turno coincide con el pendiente y está completado. Una interrupción provisional sin fecha de término mantiene la espera. Tras reiniciar, perder conexión o detectar un fallo, la aplicación devuelve la instrucción al borrador por delante del texto que estabas escribiendo. No cambia de cuenta para enviarla.

Faltan el selector de cuentas y chats, administración completa de cuadros, adjuntos, modo directo, cancelación y bandeja. La validación con múltiples cuentas reales sigue pendiente. Las vistas de demostración y los modos de lectura no envían mensajes.

La comprobación opcional --check-live requiere dos argumentos adicionales, la ruta absoluta de codex.exe y la de un archivo privado con seis identificadores de hilos de ensayo distintos, uno por línea. Solo realiza una consulta de cuota y lee hasta cuatro turnos recientes por hilo. Ejecuta desde una carpeta de prueba. check.log contiene contadores y estado de la comprobación. No incluir el archivo de identificadores en Git.

Se muestra el porcentaje disponible de las ventanas vigentes comunicado por Codex. Si falta una cuota válida, se indica que no hay datos. Con una cuenta se muestra arriba a la derecha. La demostración de dos cuentas repite la cuota del propietario en cada cuadro. Los ejemplos de demostración son estáticos. La cuota general puede diferir de límites específicos por modelo.

## Lectura continua en el piloto

El modo --watch recibe la ruta absoluta de codex.exe y un archivo privado con un identificador de ensayo por línea. Admite en total entre uno y seis cuadros. La sesión del proceso queda vinculada al usuario y espacio de trabajo que identifica Codex en la primera lectura. La asociación automática dura hasta cerrar el piloto. El modo --check-watch ejercita la misma ventana fuera de pantalla, interrumpe exclusivamente su proceso hijo de ensayo y comprueba la recuperación del historial y la lectura siguiente. Usar solo con hilos de ensayo inactivos.

Para perfiles ya autenticados, --watch-profiles recibe la ruta absoluta de codex.exe y la de un JSON privado fuera del repositorio. Se espera un arreglo de objetos con home (directorio absoluto del perfil), userId, chatgptAccountId y threads (lista de identificadores). No guardar credenciales en ese archivo. No se han validado dos sesiones reales. El programa no inicia sesión ni copia credenciales. Asigna CODEX_HOME al hijo correspondiente, evita directorios e identidades repetidos y comprueba la identidad antes y después de leer cada grupo de hilos. El archivo contiene metadatos sensibles. No se incluye en la copia pública.

Cada perfil tiene un lector independiente. Consulta inicialmente hasta cuatro turnos por cuadro aproximadamente cada tres segundos. En el modo interactivo, si Codex indica que quedan turnos anteriores, pulsa **Más** o **Cargar anteriores**. La ventana de ese cuadro crece en bloques de ocho hasta un máximo de 25 turnos durante la sesión. La conciliación de envíos sigue usando solo los últimos cuatro. La cuota se consulta como máximo una vez por minuto durante una sesión estable. La desconexión conserva el historial previo y espacia los reintentos hasta 30 s. Un cambio de identidad oculta los mensajes y la cuota de ese perfil. La consulta no modifica la sesión del escritorio. Los modos --watch y --watch-profiles no procesan envíos. Quedan pendientes la gestión de cuentas desde la interfaz y la validación con dos cuentas independientes.


## Ensayo de estabilidad de solo lectura

CodexKeep.exe --soak <ruta-absoluta-codex.exe> <archivo-privado-de-seis-hilos> abre una ventana visible durante ocho horas efectivas. Usa seis hilos de ensayo con consultas y respuestas terminadas y déjalos inactivos. Ejecuta desde una carpeta local de prueba con permiso de escritura. El archivo keep-soak-<pid>.log guarda tiempos y estados sin textos ni identificadores de chat. Cada ejecución comienza desde cero. Solo done=true acredita que alcanzó el tiempo objetivo de ese modo. Revisa también las pausas y alertas.

Solo cuentan intervalos consecutivos con lecturas correctas, los seis historiales iguales a la primera lectura válida y los seis editores visibles. Minimizar, perder la identidad o la conexión, o pasar más de un minuto entre muestras interrumpe el cómputo. La variante --check-soak usa la misma validación fuera de pantalla durante seis segundos para comprobar el mecanismo. No acredita las ocho horas.

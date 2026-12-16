# CodexKeep

**Hasta seis conversaciones de Codex en una ventana nativa de Windows.** Puedes seguir la respuesta de un hilo mientras escribes en otro. Puedes arrastrar los cuadros para ordenarlos, retirarlos de la ventana y recuperarlos con **Deshacer**. Cada hilo conserva su borrador y admite una instrucción adicional en espera.

El cliente está en desarrollo. La versión nativa usa Rust, Win32 y GDI. Se comunica con Codex App Server por entrada y salida estándar y funciona sin .NET. Es un proyecto independiente que utiliza un protocolo experimental de Codex.

[Arquitectura](docs/arquitectura.md) · [Resultados y reproducción](docs/validacion.md) · [Seguridad y privacidad](SECURITY.md) · [Guía del cliente nativo](Rust/Next/engine/README.md)

## Probar sin iniciar sesión

Necesitas Windows x64, PowerShell 7, Rust estable con Cargo para MSVC x64, las herramientas de C++ de Visual Studio y el SDK de Windows. Desde la raíz del repositorio, ejecuta lo siguiente.

~~~powershell
Set-Location Rust/Next
./build-engine.ps1
./engine/target/release/CodexKeep.exe --demo
~~~

La primera compilación puede descargar dependencias. El script ejecuta las pruebas locales y comprueba dos distribuciones de seis cuadros. La demostración usa conversaciones sintéticas y tiene los envíos deshabilitados. Para ver la distribución con dos cuentas simuladas, cambia `--demo` por `--demo-multi`.

## Trabajar con conversaciones reales

Con una sesión iniciada en Codex para Windows, abre `CodexKeep.exe` con un doble clic y pulsa **Añadir chat**. El cliente localiza el paquete de Codex registrado en Windows. También puedes [crear un ZIP portátil](Rust/Next/engine/README.md#paquete-portátil-de-prueba) desde la compilación local. Busca una conversación por título, proyecto o ruta de carpeta. Para iniciar otra, elige **Nuevo chat en carpeta…** y confirma una carpeta existente. Consulta la [guía del modo interactivo](Rust/Next/engine/README.md#espacio-de-trabajo-con-envíos-reales) y empieza con hilos de ensayo. **Enter envía un mensaje real** que puede consumir cuota y ejecutar herramientas.

- **Continuidad.** Cada cuadro corresponde a un hilo de Codex. La aplicación vuelve a leer las conversaciones al recuperar la conexión y verifica la identidad de la cuenta antes de mostrar datos nuevos.
- **Entrega.** El cliente guarda el pendiente cifrado antes de solicitar el envío. Si no puede confirmar el resultado, conserva el mensaje para revisión. Una desconexión no genera un reenvío automático. Puedes solicitar el retiro de un mensaje mientras siga en la cola de Codex.
- **Adjuntos.** Elige archivos, arrástralos o pega una captura. Las imágenes se incluyen como entradas visuales. Los demás archivos se indican mediante su ruta local.
- **Privacidad.** Windows DPAPI protege los borradores, la cola, los títulos locales y las notas privadas. Las credenciales permanecen en Codex. El archivo de importación se mantiene fuera del repositorio.
- **Repositorios.** Cada cuadro muestra la rama local y señala cuándo dos chats comparten la misma copia de trabajo. Puedes seguir varias carpetas desde el menú del cuadro.
- **Cuota.** Con un perfil, el indicador aparece en el encabezado. Con varios, cada cuadro muestra la cuota de su cuenta. La validación con dos cuentas reales está pendiente.

## Estado de la migración

| Implementación | Para qué se conserva | Dependencias de ejecución |
| --- | --- | --- |
| [CodexKeep nativo](Rust/Next/engine) | Desarrollo activo del cliente y del motor de conversación | Windows y Codex para sesiones reales |
| [Híbrido](Rust/Next/Host) | Comparar la interfaz Win32 con el motor anterior | Windows y .NET 8 |
| [Codex Matrix 1.2](CodexMatrix-1.2) | Referencia funcional previa a la migración | Windows y .NET 8 con WPF |

La [bandeja de Windows](Rust/Next/engine/README.md#bandeja-de-windows) permite configurar el atajo global y consultar el consumo de recursos. Desde ese menú también puedes [administrar cuentas](Rust/Next/engine/README.md#administrar-cuentas) con sesiones ya iniciadas. El [modo directo experimental](Rust/Next/engine/README.md#modo-directo-experimental) permite solicitar la interrupción de los turnos iniciados desde el cliente. La [matriz de validación](docs/validacion.md) separa las pruebas de cada implementación y las comprobaciones que aún requieren una sesión real.

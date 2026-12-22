@echo off
rem Actualiza Partitura Libre a la ultima version con doble clic, sin descomprimir nada a mano.
rem Para las instalaciones 1.x (Python) que no pueden actualizarse solas porque su Python no reconoce el
rem certificado de GitHub: PowerShell usa la conexion segura de Windows, que si lo reconoce.
rem Conserva data, config, models, runtime y logs. Despues, la version nueva se actualiza sola.
set "PL_BAT=%~f0"
powershell -NoProfile -ExecutionPolicy Bypass -Command "$s = [IO.File]::ReadAllText($env:PL_BAT, [Text.Encoding]::UTF8); iex $s.Substring($s.IndexOf('#' + 'PS' + '#'))"
if errorlevel 1 (pause & exit /b 1)
exit /b
#PS#
$ErrorActionPreference = 'Stop'
$ProgressPreference = 'SilentlyContinue'   # con la barra de progreso, PowerShell 5 descarga muchisimo mas lento
try {
    [Net.ServicePointManager]::SecurityProtocol = [Net.SecurityProtocolType]::Tls12
    Add-Type -AssemblyName System.Windows.Forms
    function Aviso($texto, $icono = 'Information') {
        [void][Windows.Forms.MessageBox]::Show($texto, 'Partitura Libre', 'OK', $icono)
    }

    # La carpeta del programa: la de este archivo, o los sitios habituales, o se pregunta
    $d = @((Split-Path $env:PL_BAT), 'C:\PartituraLibre', "$env:USERPROFILE\PartituraLibre",
           "$env:USERPROFILE\Desktop\PartituraLibre", "$env:USERPROFILE\Downloads\PartituraLibre", "$env:USERPROFILE\Documents\PartituraLibre") |
         Where-Object { Test-Path (Join-Path $_ 'PartituraLibre.exe') } | Select-Object -First 1
    if (-not $d) {
        $f = New-Object Windows.Forms.FolderBrowserDialog
        $f.Description = 'Elige la carpeta de Partitura Libre (la que tiene PartituraLibre.exe)'
        if ($f.ShowDialog() -ne 'OK') { exit 1 }
        $d = $f.SelectedPath
        if (-not (Test-Path (Join-Path $d 'PartituraLibre.exe'))) { Aviso "En $d no esta PartituraLibre.exe." 'Error'; exit 1 }
    }
    Write-Host "Actualizando Partitura Libre en $d ..."

    $tmp = Join-Path $env:TEMP 'PartituraLibre-actualizar'
    Remove-Item $tmp -Recurse -Force -ErrorAction SilentlyContinue
    New-Item -ItemType Directory $tmp | Out-Null
    $zip = $env:PARTITURA_LIBRE_ZIP   # solo para las pruebas: un .zip local en vez del de GitHub
    $junto = Join-Path (Split-Path $env:PL_BAT) 'PartituraLibre-windows11-x64.zip'   # p. ej. en un pendrive, junto a este archivo
    if (-not $zip -and (Test-Path $junto)) { $zip = $junto }
    if (-not $zip) {
        $zip = Join-Path $tmp 'PartituraLibre.zip'
        Write-Host 'Descargando la ultima version...'
        Invoke-WebRequest 'https://github.com/aemon1977/PartituraLibre/releases/latest/download/PartituraLibre-windows11-x64.zip' -OutFile $zip -UseBasicParsing
    }
    Write-Host 'Descomprimiendo...'
    # .NET directo: Expand-Archive falla si PowerShell 5 se abre desde PowerShell 7 (se mezclan sus modulos)
    Add-Type -AssemblyName System.IO.Compression.FileSystem
    [IO.Compression.ZipFile]::ExtractToDirectory($zip, (Join-Path $tmp 'x'))
    $nueva = Join-Path $tmp 'x\PartituraLibre'
    if (-not (Test-Path (Join-Path $nueva 'PartituraLibre.exe'))) { throw 'El paquete descargado no es el de Partitura Libre.' }

    # Cerrar el programa si esta abierto (solo lo que se ejecuta desde su carpeta)
    Get-Process | Where-Object { $_.Path -and $_.Path.StartsWith("$d\", 'OrdinalIgnoreCase') } | Stop-Process -Force
    Start-Sleep -Seconds 2

    # Sustituir el programa. app\ solo lo necesitan las 1.x para actualizarse solas; aqui no hace falta.
    Get-ChildItem $nueva | Where-Object { $_.Name -ne 'app' } | ForEach-Object {
        Copy-Item $_.FullName $d -Recurse -Force
    }
    Remove-Item $tmp -Recurse -Force -ErrorAction SilentlyContinue
    Write-Host 'Listo.'
    if (-not $env:PARTITURA_LIBRE_ZIP) {
        Start-Process (Join-Path $d 'PartituraLibre.exe') -WorkingDirectory $d
        Aviso 'Partitura Libre se ha actualizado. A partir de ahora se actualiza solo.'
    }
} catch {
    Write-Host "ERROR: $_"
    if (-not $env:PARTITURA_LIBRE_ZIP) { Aviso "No se pudo actualizar: $_`n`nRevisa la conexion a Internet y vuelve a intentarlo." 'Error' }
    exit 1
}

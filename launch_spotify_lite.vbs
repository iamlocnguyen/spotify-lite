' Silent launcher for Spotify Lite v0.3 (Native Rust iced + rodio, ~25 MB RAM, 0% ads).
Set fso = CreateObject("Scripting.FileSystemObject")
Set shell = CreateObject("WScript.Shell")

baseDir = fso.GetParentFolderName(WScript.ScriptFullName)
releaseExe = baseDir & "\target\release\spotify-lite.exe"
debugExe = baseDir & "\target\debug\spotify-lite.exe"

If fso.FileExists(releaseExe) Then
    shell.Run """" & releaseExe & """", 1, False
ElseIf fso.FileExists(debugExe) Then
    shell.Run """" & debugExe & """", 1, False
Else
    MsgBox "Spotify Lite binary not found. Run 'cargo build --release' in " & baseDir, vbExclamation, "Spotify Lite"
End If

; Current-user install. Leave default associations and user data alone.
Unicode true
ManifestDPIAware true
RequestExecutionLevel user
Name "TorrentNG"
OutFile "${OUTPUT}"
InstallDir "$LOCALAPPDATA\Programs\TorrentNG"
SetCompressor /SOLID lzma
!include "MUI2.nsh"
!include "LogicLib.nsh"
!define REG "Software\Microsoft\Windows\CurrentVersion\Uninstall\TorrentNG"
!define CAP "Software\TorrentNG\Capabilities"
!define CLS "Software\Classes"
!insertmacro MUI_PAGE_WELCOME
!insertmacro MUI_PAGE_INSTFILES
!insertmacro MUI_PAGE_FINISH
!insertmacro MUI_UNPAGE_CONFIRM
!insertmacro MUI_UNPAGE_INSTFILES
!insertmacro MUI_LANGUAGE "English"

!ifdef SIGNED
!uninstfinalize 'signtool.exe sign /fd SHA256 /sha1 "$%TNG_WINDOWS_CERT_SHA1%" /tr "$%TNG_WINDOWS_TIMESTAMP_URL%" /td SHA256 "%1"' = 0
!uninstfinalize 'signtool.exe verify /pa /all "%1"' = 0
!endif

Function .onInit
  ; Do not let a command-line override turn an upgrade into an overwrite elsewhere.
  StrCpy $INSTDIR "$LOCALAPPDATA\Programs\TorrentNG"
  IfFileExists "$INSTDIR\.torrentng-install" ready
  IfFileExists "$INSTDIR\*.*" 0 ready
  MessageBox MB_OK|MB_ICONSTOP "This folder already contains files from another installation. Move them before installing." /SD IDOK
  Abort
ready:
FunctionEnd

Section "TorrentNG"
  SetShellVarContext current
  SetOutPath "$INSTDIR"
  SetOverwrite on
  File "${SOURCE}\TorrentNG.exe"
  File "${SOURCE}\torrentngd.exe"
  File "${SOURCE}\README.txt"
  File "${SOURCE}\Register-TorrentNG.ps1"
  SetOutPath "$INSTDIR\tools"
  File "${SOURCE}\tools\*.py"
  SetOutPath "$INSTDIR"
  WriteUninstaller "$INSTDIR\Uninstall.exe"
  FileOpen $0 "$INSTDIR\.torrentng-install" w
  FileWrite $0 "${VERSION}"
  FileClose $0
  CreateShortcut "$SMPROGRAMS\TorrentNG.lnk" "$INSTDIR\TorrentNG.exe"
  WriteRegStr HKCU "${REG}" "DisplayName" "TorrentNG"
  WriteRegStr HKCU "${REG}" "DisplayVersion" "${VERSION}"
  WriteRegStr HKCU "${REG}" "DisplayIcon" "$INSTDIR\TorrentNG.exe"
  WriteRegStr HKCU "${REG}" "InstallLocation" "$INSTDIR"
  WriteRegStr HKCU "${REG}" "UninstallString" '"$INSTDIR\Uninstall.exe"'
  WriteRegDWORD HKCU "${REG}" "NoModify" 1
  WriteRegDWORD HKCU "${REG}" "NoRepair" 1
  WriteRegStr HKCU "${CLS}\TorrentNG.File" "" "TorrentNG torrent file"
  WriteRegStr HKCU "${CLS}\TorrentNG.File\shell\open\command" "" '"$INSTDIR\TorrentNG.exe" "%1"'
  WriteRegStr HKCU "${CLS}\TorrentNG.Magnet" "" "TorrentNG magnet link"
  WriteRegStr HKCU "${CLS}\TorrentNG.Magnet" "URL Protocol" ""
  WriteRegStr HKCU "${CLS}\TorrentNG.Magnet\shell\open\command" "" '"$INSTDIR\TorrentNG.exe" "%1"'
  WriteRegStr HKCU "${CLS}\.torrent\OpenWithProgids" "TorrentNG.File" ""
  WriteRegStr HKCU "${CAP}" "ApplicationName" "TorrentNG"
  WriteRegStr HKCU "${CAP}" "ApplicationDescription" "Review torrent files and magnet links in TorrentNG."
  WriteRegStr HKCU "${CAP}\FileAssociations" ".torrent" "TorrentNG.File"
  WriteRegStr HKCU "${CAP}\URLAssociations" "magnet" "TorrentNG.Magnet"
  WriteRegStr HKCU "Software\RegisteredApplications" "TorrentNG" "${CAP}"
  System::Call 'shell32::SHChangeNotify(i 0x8000000, i 0, p 0, p 0)'
SectionEnd

Section "Uninstall"
  SetShellVarContext current
  StrCmp $INSTDIR "$LOCALAPPDATA\Programs\TorrentNG" 0 refuse
  IfFileExists "$INSTDIR\.torrentng-install" 0 refuse
  Delete "$SMPROGRAMS\TorrentNG.lnk"
  DeleteRegKey HKCU "${REG}"
  ReadRegStr $0 HKCU "${CLS}\TorrentNG.File\shell\open\command" ""
  ${If} $0 == '"$INSTDIR\TorrentNG.exe" "%1"'
    DeleteRegValue HKCU "Software\RegisteredApplications" "TorrentNG"
    DeleteRegValue HKCU "${CLS}\.torrent\OpenWithProgids" "TorrentNG.File"
    DeleteRegKey HKCU "${CLS}\TorrentNG.File"
    DeleteRegKey HKCU "${CLS}\TorrentNG.Magnet"
    DeleteRegKey HKCU "${CAP}"
  ${EndIf}
  Delete "$INSTDIR\TorrentNG.exe"
  Delete "$INSTDIR\torrentngd.exe"
  Delete "$INSTDIR\README.txt"
  Delete "$INSTDIR\Register-TorrentNG.ps1"
  Delete "$INSTDIR\tools\practice_download.py"
  Delete "$INSTDIR\tools\tng_state.py"
  Delete "$INSTDIR\tools\tng_ops.py"
  Delete "$INSTDIR\tools\tng_targets.py"
  Delete "$INSTDIR\tools\tng_library.py"
  Delete "$INSTDIR\tools\tng_publish.py"
  Delete "$INSTDIR\tools\tng_finish.py"
  Delete "$INSTDIR\tools\tng_remote.py"
  RMDir "$INSTDIR\tools"
  Delete "$INSTDIR\.torrentng-install"
  Delete "$INSTDIR\Uninstall.exe"
  RMDir "$INSTDIR"
  System::Call 'shell32::SHChangeNotify(i 0x8000000, i 0, p 0, p 0)'
  Goto done
refuse:
  Abort
done:
SectionEnd

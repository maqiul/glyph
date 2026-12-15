!include "MUI2.nsh"

Name "Glyph"
OutFile "${OUTPUT}"
InstallDir "$LOCALAPPDATA\Glyph"
RequestExecutionLevel user

!insertmacro MUI_PAGE_DIRECTORY
!insertmacro MUI_PAGE_INSTFILES
!insertmacro MUI_UNPAGE_CONFIRM
!insertmacro MUI_UNPAGE_INSTFILES
!insertmacro MUI_LANGUAGE "English"

Section "Glyph"
  SetOutPath "$INSTDIR"
  File "${BINARY}"
  File "${ICON}"
  WriteUninstaller "$INSTDIR\uninstall.exe"

  CreateDirectory "$SMPROGRAMS\Glyph"
  CreateShortcut "$SMPROGRAMS\Glyph\Glyph.lnk" "$INSTDIR\glyph-gpui.exe"
  CreateShortcut "$SMPROGRAMS\Glyph\Uninstall Glyph.lnk" "$INSTDIR\uninstall.exe"

  WriteRegStr HKCU "Software\Classes\glyph.md" "" "Markdown Document"
  WriteRegStr HKCU "Software\Classes\glyph.md" "FriendlyTypeName" "Markdown Document"
  WriteRegStr HKCU "Software\Classes\glyph.md\DefaultIcon" "" "$INSTDIR\glyph-gpui.exe,0"
  WriteRegStr HKCU "Software\Classes\glyph.md\shell\open\command" "" '"$INSTDIR\glyph-gpui.exe" "%1"'
  WriteRegStr HKCU "Software\Classes\.md" "" "glyph.md"
  WriteRegStr HKCU "Software\Classes\.markdown" "" "glyph.md"
  WriteRegStr HKCU "Software\Classes\.mdown" "" "glyph.md"
  WriteRegStr HKCU "Software\Classes\.mkd" "" "glyph.md"
  WriteRegStr HKCU "Software\Classes\.mkdn" "" "glyph.md"
  System::Call 'shell32::SHChangeNotify(i 0x8000000, i 0, i 0, i 0)'
SectionEnd

Section "Uninstall"
  Delete "$INSTDIR\glyph-gpui.exe"
  Delete "$INSTDIR\glyph.ico"
  Delete "$INSTDIR\uninstall.exe"
  RMDir "$INSTDIR"
  Delete "$SMPROGRAMS\Glyph\Glyph.lnk"
  Delete "$SMPROGRAMS\Glyph\Uninstall Glyph.lnk"
  RMDir "$SMPROGRAMS\Glyph"
  DeleteRegKey HKCU "Software\Classes\glyph.md"
  DeleteRegValue HKCU "Software\Classes\.md" ""
  DeleteRegValue HKCU "Software\Classes\.markdown" ""
  DeleteRegValue HKCU "Software\Classes\.mdown" ""
  DeleteRegValue HKCU "Software\Classes\.mkd" ""
  DeleteRegValue HKCU "Software\Classes\.mkdn" ""
  System::Call 'shell32::SHChangeNotify(i 0x8000000, i 0, i 0, i 0)'
SectionEnd

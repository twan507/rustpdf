; RustPDF NSIS installer hooks — Modern Setup UI, Windows 10/11 Default PDF Association & Explorer Preview registration
; Included automatically by Tauri v2 NSIS bundler via bundle.windows.nsis.installerHooks.

; Modern MUI2 visual polish
!define MUI_HEADERIMAGE_RIGHT
!define MUI_HEADERIMAGE_BITMAP_STRETCH "AspectFitHeight"
!define MUI_HEADERIMAGE_UNBITMAP_STRETCH "AspectFitHeight"
!define MUI_WELCOMEFINISHPAGE_BITMAP_STRETCH "FitControl"
!define MUI_UNWELCOMEFINISHPAGE_BITMAP "${TAURIDIR}\nsis\sidebar.bmp"
!define MUI_UNWELCOMEFINISHPAGE_BITMAP_STRETCH "FitControl"
!define MUI_BGCOLOR "FFFFFF"
!define MUI_TEXTCOLOR "1C1917"
!define MUI_ABORTWARNING

; Detect at compile time whether RUSTPDF_UPDATE_URL is set and non-empty.
; NSIS leaves an unset $%VAR% unexpanded as literal "$%VAR%", so compare against both empty and
; a two-part concatenation that cannot itself expand as an environment variable.
!define _RUSTPDF_ENV_PREFIX "X$"
!define _RUSTPDF_ENV_SUFFIX "%RUSTPDF_UPDATE_URL%"
!if "X$%RUSTPDF_UPDATE_URL%" != "X"
  !if "X$%RUSTPDF_UPDATE_URL%" != "${_RUSTPDF_ENV_PREFIX}${_RUSTPDF_ENV_SUFFIX}"
    !define RUSTPDF_HAS_UPDATE_URL
  !endif
!endif
!undef _RUSTPDF_ENV_PREFIX
!undef _RUSTPDF_ENV_SUFFIX

Var RustPdfSidebarBmp

; Resample a DIB with Win32 GDI HALFTONE (+ optional aspect-preserving center crop)
; Stack in (pushed in reverse): hwnd, bmpPath, coverMode (0|1), deleteOld (0|1)
; Stack out: hDstBitmap (or 0 on failure)
!macro RUSTPDF_HALFTONE_BITMAP_BODY
  System::Store "S"
  Pop $0
  Pop $1
  Pop $2
  Pop $3

  ${If} $0 == 0
    Push 0
    System::Store "L"
    Return
  ${EndIf}

  System::Alloc 16
  Pop $4
  System::Call 'USER32::GetClientRect(pr0, pr4)'
  System::Call '*$4(i, i, i.r5, i.r6)'
  System::Free $4
  ${If} $5 <= 0
  ${OrIf} $6 <= 0
    Push 0
    System::Store "L"
    Return
  ${EndIf}
  StrCpy $R7 $5
  StrCpy $R8 $6

  ; IMAGE_BITMAP (0), LR_LOADFROMFILE | LR_CREATEDIBSECTION (0x2010)
  System::Call 'USER32::LoadImageW(p0, tr1, i0, i0, i0, i0x2010)p.r7'
  ${If} $7 == 0
    Push 0
    System::Store "L"
    Return
  ${EndIf}

  System::Alloc 24
  Pop $4
  System::Call 'GDI32::GetObjectW(pr7, i24, pr4)'
  System::Call '*$4(i, i.r8, i.r9)'
  System::Free $4
  ${If} $9 < 0
    IntOp $9 0 - $9
  ${EndIf}
  ${If} $8 <= 0
  ${OrIf} $9 <= 0
    System::Call 'GDI32::DeleteObject(pr7)'
    Push 0
    System::Store "L"
    Return
  ${EndIf}

  StrCpy $R0 0
  StrCpy $R1 0
  StrCpy $R2 $8
  StrCpy $R3 $9
  ${If} $2 = 1
    IntOp $4 $8 * $R8
    IntOp $5 $R7 * $9
    ${If} $4 > $5
      IntOp $R2 $R7 * $9
      IntOp $R2 $R2 / $R8
      ${If} $R2 > $8
        StrCpy $R2 $8
      ${EndIf}
      ${If} $R2 < 1
        StrCpy $R2 1
      ${EndIf}
      IntOp $R0 $8 - $R2
      IntOp $R0 $R0 / 2
    ${ElseIf} $4 < $5
      IntOp $R3 $R8 * $8
      IntOp $R3 $R3 / $R7
      ${If} $R3 > $9
        StrCpy $R3 $9
      ${EndIf}
      ${If} $R3 < 1
        StrCpy $R3 1
      ${EndIf}
      IntOp $R1 $9 - $R3
      IntOp $R1 $R1 / 2
    ${EndIf}
  ${EndIf}

  ; Create compatible bitmap from screen DC (never memory DC) so full 32bpp color is preserved
  System::Call 'USER32::GetDC(p0)p.r4'
  System::Call 'GDI32::CreateCompatibleDC(pr4)p.r5'
  StrCpy $R4 $5
  System::Call 'GDI32::CreateCompatibleDC(pr4)p.r5'
  StrCpy $R5 $5
  System::Call 'GDI32::CreateCompatibleBitmap(pr4, i$R7, i$R8)p.r5'
  StrCpy $R6 $5
  System::Call 'USER32::ReleaseDC(p0, pr4)'

  ${If} $R4 == 0
  ${OrIf} $R5 == 0
  ${OrIf} $R6 == 0
    ${If} $R4 != 0
      System::Call 'GDI32::DeleteDC(p$R4)'
    ${EndIf}
    ${If} $R5 != 0
      System::Call 'GDI32::DeleteDC(p$R5)'
    ${EndIf}
    ${If} $R6 != 0
      System::Call 'GDI32::DeleteObject(p$R6)'
    ${EndIf}
    System::Call 'GDI32::DeleteObject(pr7)'
    Push 0
    System::Store "L"
    Return
  ${EndIf}

  System::Call 'GDI32::SelectObject(p$R4, pr7)p.r5'
  System::Call 'GDI32::SelectObject(p$R5, p$R6)p.r6'
  System::Call 'GDI32::SetStretchBltMode(p$R5, i4)'
  System::Call 'GDI32::SetBrushOrgEx(p$R5, i0, i0, p0)'
  System::Call 'GDI32::StretchBlt(p$R5, i0, i0, i$R7, i$R8, p$R4, i$R0, i$R1, i$R2, i$R3, i0x00CC0020)'
  System::Call 'GDI32::SelectObject(p$R4, pr5)'
  System::Call 'GDI32::SelectObject(p$R5, pr6)'
  System::Call 'GDI32::DeleteDC(p$R4)'
  System::Call 'GDI32::DeleteDC(p$R5)'
  System::Call 'GDI32::DeleteObject(pr7)'

  ; STM_SETIMAGE (0x0172), IMAGE_BITMAP (0)
  SendMessage $0 0x0172 0 $R6 $4
  ${If} $3 = 1
  ${AndIf} $4 != 0
  ${AndIf} $4 != $R6
    System::Call 'GDI32::DeleteObject(pr4)'
  ${EndIf}
  System::Call 'USER32::InvalidateRect(pr0, p0, i1)'

  Push $R6
  System::Store "L"
!macroend

Function RustPdfApplyHalftoneBitmap
  !insertmacro RUSTPDF_HALFTONE_BITMAP_BODY
FunctionEnd

Function un.RustPdfApplyHalftoneBitmap
  !insertmacro RUSTPDF_HALFTONE_BITMAP_BODY
FunctionEnd

Function RustPdfApplySidebarHalftone
  FindWindow $1 "#32770" "" $HWNDPARENT
  ${If} $1 != 0
    StrCpy $0 0
    ${Do}
      System::Call 'USER32::FindWindowExW(pr1, pr0, w"Static", p0)p.r0'
      ${If} $0 == 0
        ${Break}
      ${EndIf}
      System::Call 'USER32::GetWindowLongW(pr0, i-16)i.r2'
      IntOp $2 $2 & 0x1F
      ${If} $2 = 14
        ${Break}
      ${EndIf}
    ${Loop}
    ${If} $0 != 0
      ${If} $RustPdfSidebarBmp != ""
      ${AndIf} $RustPdfSidebarBmp != 0
        System::Call 'GDI32::DeleteObject(p$RustPdfSidebarBmp)'
        StrCpy $RustPdfSidebarBmp ""
      ${EndIf}
      Push 0
      Push 1
      Push "$PLUGINSDIR\modern-wizard.bmp"
      Push $0
      Call RustPdfApplyHalftoneBitmap
      Pop $RustPdfSidebarBmp
    ${EndIf}
  ${EndIf}
FunctionEnd

Function RustPdfWelcomeShow
  Call RustPdfApplySidebarHalftone
FunctionEnd

Function RustPdfFinishShow
  Call RustPdfApplySidebarHalftone
FunctionEnd

Function RustPdfOnGuiInit
  GetDlgItem $0 $HWNDPARENT 1046
  ${If} $0 != 0
    Push 1
    Push 0
    Push "$PLUGINSDIR\modern-header.bmp"
    Push $0
    Call RustPdfApplyHalftoneBitmap
    Pop $0
  ${EndIf}
FunctionEnd

Function un.RustPdfOnGuiInit
  GetDlgItem $0 $HWNDPARENT 1046
  ${If} $0 != 0
    Push 1
    Push 0
    Push "$PLUGINSDIR\modern-header.bmp"
    Push $0
    Call un.RustPdfApplyHalftoneBitmap
    Pop $0
  ${EndIf}
FunctionEnd

!define MUI_CUSTOMFUNCTION_GUIINIT RustPdfOnGuiInit
!define MUI_CUSTOMFUNCTION_UNGUIINIT un.RustPdfOnGuiInit
!define MUI_PAGE_CUSTOMFUNCTION_SHOW RustPdfWelcomeShow

!define MUI_WELCOMEPAGE_TITLE "Welcome to RustPDF Setup"
!define MUI_WELCOMEPAGE_TEXT "Setup will install RustPDF on your computer.$\r$\n$\r$\n• Crisp PDF & Markdown viewer and editor$\r$\n• CAD annotations, measurements & PKI signing$\r$\n• Windows Explorer preview & .pdf / .md integration$\r$\n$\r$\nClick Next to continue."

!macro NSIS_HOOK_PREFINISHPAGE
  !define MUI_PAGE_CUSTOMFUNCTION_SHOW RustPdfFinishShow
  !define MUI_FINISHPAGE_TITLE "RustPDF is ready to use"
  !define MUI_FINISHPAGE_TEXT "RustPDF ${VERSION} has been installed on your computer.$\r$\n$\r$\nClick Finish to close Setup."
  !define MUI_FINISHPAGE_LINK "Visit the RustPDF website"
  !define MUI_FINISHPAGE_LINK_LOCATION "https://rustpdf.twan.io.vn/"
  !define MUI_FINISHPAGE_LINK_COLOR "D94A27"
!macroend

; Always rename (never delete) an existing binary or DLL to the first free `<path>.old1`..`.old99`.
; Running RustPDF / Explorer processes keep executing from the renamed file, and a failed update
; can restore the missing file from its newest `.old*` backup.
!macro RUSTPDF_MOVE_ASIDE FULLPATH
  ${If} ${FileExists} "${FULLPATH}"
    StrCpy $R0 1
    ${Do}
      ${If} $R0 > 99
        ${Break}
      ${EndIf}
      ${IfNot} ${FileExists} "${FULLPATH}.old$R0"
        ClearErrors
        Rename "${FULLPATH}" "${FULLPATH}.old$R0"
        ${IfNot} ${Errors}
          ${Break}
        ${EndIf}
      ${EndIf}
      IntOp $R0 $R0 + 1
    ${Loop}
  ${EndIf}
!macroend

!macro NSIS_HOOK_PREINSTALL
  ClearErrors
  ReadEnvStr $R1 "RUSTPDF_KEEP_RUNNING"
  ClearErrors
  ${If} $R1 != "1"
    ; Prompt/close running RustPDF before renaming any DLL so clicking Cancel leaves the app intact.
    Push $R1
    !insertmacro CheckIfAppIsRunning "$INSTDIR\${MAINBINARYNAME}.exe" "${PRODUCTNAME}"
    Pop $R1
  ${EndIf}
  !insertmacro RUSTPDF_MOVE_ASIDE "$INSTDIR\bin\pdfium.dll"
  !insertmacro RUSTPDF_MOVE_ASIDE "$INSTDIR\bin\rustpdf_shell_preview.dll"
  !insertmacro RUSTPDF_MOVE_ASIDE "$INSTDIR\bin\tesseract55.dll"
  !insertmacro RUSTPDF_MOVE_ASIDE "$INSTDIR\bin\leptonica-1.87.0.dll"
  ${If} $R1 == "1"
    !insertmacro RUSTPDF_MOVE_ASIDE "$INSTDIR\${MAINBINARYNAME}.exe"
  ${EndIf}
!macroend

!macro NSIS_HOOK_POSTINSTALL
  ; 1. Clean RustPDF.Document ProgID with custom document icon
  WriteRegStr SHCTX "Software\Classes\RustPDF.Document" "" "PDF Document (RustPDF)"
  WriteRegStr SHCTX "Software\Classes\RustPDF.Document" "FriendlyTypeName" "PDF Document (RustPDF)"
  WriteRegStr SHCTX "Software\Classes\RustPDF.Document\DefaultIcon" "" "$\"$INSTDIR\icons\rustpdf-doc.ico$\",0"
  WriteRegStr SHCTX "Software\Classes\RustPDF.Document\shell" "" "open"
  WriteRegStr SHCTX "Software\Classes\RustPDF.Document\shell\open" "" "Open with RustPDF"
  WriteRegStr SHCTX "Software\Classes\RustPDF.Document\shell\open" "FriendlyAppName" "RustPDF"
  WriteRegStr SHCTX "Software\Classes\RustPDF.Document\shell\open\command" "" "$\"$INSTDIR\${MAINBINARYNAME}.exe$\" $\"%1$\""

  ; 1b. Separate RustPDF.Markdown ProgID with dedicated blue Markdown document icon
  WriteRegStr SHCTX "Software\Classes\RustPDF.Markdown" "" "Markdown Document (RustPDF)"
  WriteRegStr SHCTX "Software\Classes\RustPDF.Markdown" "FriendlyTypeName" "Markdown Document (RustPDF)"
  WriteRegStr SHCTX "Software\Classes\RustPDF.Markdown\DefaultIcon" "" "$\"$INSTDIR\icons\rustpdf-md.ico$\",0"
  WriteRegStr SHCTX "Software\Classes\RustPDF.Markdown\shell" "" "open"
  WriteRegStr SHCTX "Software\Classes\RustPDF.Markdown\shell\open" "" "Open with RustPDF"
  WriteRegStr SHCTX "Software\Classes\RustPDF.Markdown\shell\open" "FriendlyAppName" "RustPDF"
  WriteRegStr SHCTX "Software\Classes\RustPDF.Markdown\shell\open\command" "" "$\"$INSTDIR\${MAINBINARYNAME}.exe$\" $\"%1$\""

  ; 2. Register Applications\rustpdf.exe handler (use app icon so non-PDF types never fall back to PDF doc icon)
  WriteRegStr SHCTX "Software\Classes\Applications\${MAINBINARYNAME}.exe" "FriendlyAppName" "RustPDF"
  WriteRegStr SHCTX "Software\Classes\Applications\${MAINBINARYNAME}.exe\DefaultIcon" "" "$\"$INSTDIR\${MAINBINARYNAME}.exe$\",0"
  WriteRegStr SHCTX "Software\Classes\Applications\${MAINBINARYNAME}.exe\SupportedTypes" ".pdf" ""
  WriteRegStr SHCTX "Software\Classes\Applications\${MAINBINARYNAME}.exe\SupportedTypes" ".md" ""
  WriteRegStr SHCTX "Software\Classes\Applications\${MAINBINARYNAME}.exe\SupportedTypes" ".markdown" ""
  WriteRegStr SHCTX "Software\Classes\Applications\${MAINBINARYNAME}.exe\shell\open\command" "" "$\"$INSTDIR\${MAINBINARYNAME}.exe$\" $\"%1$\""

  ; 3. Register .pdf and .md/.markdown OpenWithProgids (without hijacking default .md handler)
  WriteRegStr SHCTX "Software\Classes\.pdf" "" "RustPDF.Document"
  WriteRegStr SHCTX "Software\Classes\.pdf" "Content Type" "application/pdf"
  WriteRegStr SHCTX "Software\Classes\.pdf" "PerceivedType" "document"
  WriteRegStr SHCTX "Software\Classes\.pdf\OpenWithProgids" "RustPDF.Document" ""
  WriteRegStr SHCTX "Software\Classes\.md\OpenWithProgids" "RustPDF.Markdown" ""
  WriteRegStr SHCTX "Software\Classes\.markdown\OpenWithProgids" "RustPDF.Markdown" ""

  ; 4. Register Windows 10/11 Default Programs Capabilities & RegisteredApplications
  WriteRegStr SHCTX "Software\RustPDF\Capabilities" "ApplicationName" "RustPDF"
  WriteRegStr SHCTX "Software\RustPDF\Capabilities" "ApplicationDescription" "RustPDF — Native PDF & Markdown Viewer, Editor & CAD Markup Suite"
  WriteRegStr SHCTX "Software\RustPDF\Capabilities" "ApplicationIcon" "$\"$INSTDIR\${MAINBINARYNAME}.exe$\",0"
  WriteRegStr SHCTX "Software\RustPDF\Capabilities\FileAssociations" ".pdf" "RustPDF.Document"
  WriteRegStr SHCTX "Software\RustPDF\Capabilities\FileAssociations" ".md" "RustPDF.Markdown"
  WriteRegStr SHCTX "Software\RustPDF\Capabilities\FileAssociations" ".markdown" "RustPDF.Markdown"
  WriteRegStr SHCTX "Software\RegisteredApplications" "RustPDF" "Software\RustPDF\Capabilities"

  ; 5. Register Windows Explorer Thumbnail & Preview Handler COM DLL (system-wide HKLM under perMachine)
  ${If} ${FileExists} "$INSTDIR\bin\rustpdf_shell_preview.dll"
    WriteRegStr SHCTX "Software\Classes\CLSID\{D94A2701-5255-5354-5044-465052455631}" "" "RustPDF Shell Preview & Thumbnail Handler"
    WriteRegStr SHCTX "Software\Classes\CLSID\{D94A2701-5255-5354-5044-465052455631}" "AppID" "{6d2b5079-2f0b-48dd-ab7f-97cec514d30b}"
    WriteRegDWORD SHCTX "Software\Classes\CLSID\{D94A2701-5255-5354-5044-465052455631}" "DisableLowILProcessIsolation" 1
    WriteRegStr SHCTX "Software\Classes\CLSID\{D94A2701-5255-5354-5044-465052455631}\InprocServer32" "" "$INSTDIR\bin\rustpdf_shell_preview.dll"
    WriteRegStr SHCTX "Software\Classes\CLSID\{D94A2701-5255-5354-5044-465052455631}\InprocServer32" "ThreadingModel" "Apartment"
    WriteRegStr SHCTX "Software\Microsoft\Windows\CurrentVersion\PreviewHandlers" "{D94A2701-5255-5354-5044-465052455631}" "RustPDF Shell Preview"
    WriteRegStr SHCTX "Software\Classes\.pdf\ShellEx\{e357fccd-a995-4576-b01f-234630154e96}" "" "{D94A2701-5255-5354-5044-465052455631}"
    WriteRegStr SHCTX "Software\Classes\.pdf\ShellEx\{8895b1c6-b41f-4c1c-a562-0d564250836f}" "" "{D94A2701-5255-5354-5044-465052455631}"
  ${EndIf}

  ; 6. Broadcast shell association change so Explorer refreshes .pdf icons immediately
  System::Call "shell32::SHChangeNotify(i 0x08000000, i 0x1000, p 0, p 0)"

  ; 6b. Configure machine-wide update folders and scheduled tasks for builds with an update URL
  !ifdef RUSTPDF_HAS_UPDATE_URL
    InitPluginsDir
    File "/oname=$PLUGINSDIR\setup-update.ps1" "${TAURIDIR}\nsis\setup-update.ps1"
    ${If} ${Silent}
      nsExec::ExecToLog '"$SYSDIR\WindowsPowerShell\v1.0\powershell.exe" -NoProfile -NonInteractive -ExecutionPolicy Bypass -File "$PLUGINSDIR\setup-update.ps1" -Action Install -InstallDir "$INSTDIR" -KeepExisting'
    ${Else}
      nsExec::ExecToLog '"$SYSDIR\WindowsPowerShell\v1.0\powershell.exe" -NoProfile -NonInteractive -ExecutionPolicy Bypass -File "$PLUGINSDIR\setup-update.ps1" -Action Install -InstallDir "$INSTDIR"'
    ${EndIf}
    Pop $R0
    ${If} $R0 != 0
      DetailPrint "Failed to configure automatic update service (exit $R0)."
    ${EndIf}
  !endif

  ; 7. On Windows 10/11, if UserChoice already locks .pdf to another app (e.g., MSEdgePDF),
  ;    open Windows Default Apps directly to RustPDF for 1-click confirmation (skip in silent/passive/update/opt-out modes)
  ${IfNot} ${Silent}
  ${AndIf} $PassiveMode <> 1
  ${AndIf} $UpdateMode <> 1
    ClearErrors
    ${GetOptions} $CMDLINE "/NODEFAULTPDF" $R1
    ${If} ${Errors}
      ReadRegStr $R0 HKCU "Software\Microsoft\Windows\CurrentVersion\Explorer\FileExts\.pdf\UserChoice" "ProgId"
      ${If} $R0 != ""
      ${AndIf} $R0 != "RustPDF.Document"
        !if "${INSTALLMODE}" == "perMachine"
          nsis_tauri_utils::RunAsUser "$WINDIR\explorer.exe" "ms-settings:defaultapps?registeredAppMachine=RustPDF"
        !else
          ExecShell "open" "ms-settings:defaultapps?registeredAppUser=RustPDF"
        !endif
      ${EndIf}
    ${EndIf}
  ${EndIf}
!macroend

!macro NSIS_HOOK_POSTUNINSTALL
  ${If} $UpdateMode <> 1
    ; Remove machine-wide update scheduled tasks and %ProgramData%\RustPDF
    InitPluginsDir
    File "/oname=$PLUGINSDIR\setup-update.ps1" "${TAURIDIR}\nsis\setup-update.ps1"
    nsExec::ExecToLog '"$SYSDIR\WindowsPowerShell\v1.0\powershell.exe" -NoProfile -NonInteractive -ExecutionPolicy Bypass -File "$PLUGINSDIR\setup-update.ps1" -Action Remove'
    Pop $R0
    ${If} $R0 != 0
      DetailPrint "Failed to remove automatic update service (exit $R0)."
    ${EndIf}

    ; Clean up renamed binaries/DLLs left behind by in-place updates
    Delete /REBOOTOK "$INSTDIR\${MAINBINARYNAME}.exe.old*"
    Delete /REBOOTOK "$INSTDIR\bin\*.dll.old*"
    RMDir /REBOOTOK "$INSTDIR\bin"
    RMDir "$INSTDIR"
    SetRebootFlag false

    ; Installers downloaded by the automatic updater (never use RMDir /r on user-writable paths,
    ; as it follows junctions under elevated uninstall; cmd rd /s /q removes junctions safely)
    SetShellVarContext current
    nsExec::ExecToLog '"$SYSDIR\cmd.exe" /d /c rd /s /q "$LOCALAPPDATA\RustPDF\updates"'
    Pop $R0
    RMDir "$LOCALAPPDATA\RustPDF\resume"
    RMDir "$LOCALAPPDATA\RustPDF"
    !if "${INSTALLMODE}" == "perMachine"
      SetShellVarContext all
    !endif

    ; Clean up SHCTX (HKLM under perMachine)
    DeleteRegValue SHCTX "Software\RegisteredApplications" "RustPDF"
    DeleteRegKey SHCTX "Software\RustPDF\Capabilities"
    DeleteRegKey /ifempty SHCTX "Software\RustPDF"
    DeleteRegKey SHCTX "Software\Classes\RustPDF.Markdown"
    DeleteRegKey SHCTX "Software\Classes\Applications\${MAINBINARYNAME}.exe"
    DeleteRegValue SHCTX "Software\Classes\.pdf\OpenWithProgids" "RustPDF.Document"
    DeleteRegValue SHCTX "Software\Classes\.md\OpenWithProgids" "RustPDF.Markdown"
    DeleteRegValue SHCTX "Software\Classes\.markdown\OpenWithProgids" "RustPDF.Markdown"
    DeleteRegKey /ifempty SHCTX "Software\Classes\PDF Document"

    DeleteRegKey SHCTX "Software\Classes\CLSID\{D94A2701-5255-5354-5044-465052455631}"
    DeleteRegValue SHCTX "Software\Microsoft\Windows\CurrentVersion\PreviewHandlers" "{D94A2701-5255-5354-5044-465052455631}"

    ReadRegStr $R0 SHCTX "Software\Classes\.pdf\ShellEx\{e357fccd-a995-4576-b01f-234630154e96}" ""
    ${If} $R0 == "{D94A2701-5255-5354-5044-465052455631}"
      DeleteRegKey SHCTX "Software\Classes\.pdf\ShellEx\{e357fccd-a995-4576-b01f-234630154e96}"
    ${EndIf}
    ReadRegStr $R0 SHCTX "Software\Classes\.pdf\ShellEx\{8895b1c6-b41f-4c1c-a562-0d564250836f}" ""
    ${If} $R0 == "{D94A2701-5255-5354-5044-465052455631}"
      DeleteRegKey SHCTX "Software\Classes\.pdf\ShellEx\{8895b1c6-b41f-4c1c-a562-0d564250836f}"
    ${EndIf}

    ; Also clean up any per-user HKCU entries created in-app
    DeleteRegValue HKCU "Software\RegisteredApplications" "RustPDF"
    DeleteRegKey HKCU "Software\RustPDF\Capabilities"
    DeleteRegKey /ifempty HKCU "Software\RustPDF"
    DeleteRegKey HKCU "Software\Classes\RustPDF.Document"
    DeleteRegKey HKCU "Software\Classes\RustPDF.Markdown"
    DeleteRegKey HKCU "Software\Classes\Applications\${MAINBINARYNAME}.exe"
    DeleteRegValue HKCU "Software\Classes\.pdf\OpenWithProgids" "RustPDF.Document"
    DeleteRegValue HKCU "Software\Classes\.md\OpenWithProgids" "RustPDF.Markdown"
    DeleteRegValue HKCU "Software\Classes\.markdown\OpenWithProgids" "RustPDF.Markdown"

    DeleteRegKey HKCU "Software\Classes\CLSID\{D94A2701-5255-5354-5044-465052455631}"
    DeleteRegValue HKCU "Software\Microsoft\Windows\CurrentVersion\PreviewHandlers" "{D94A2701-5255-5354-5044-465052455631}"

    ReadRegStr $R0 HKCU "Software\Classes\.pdf\ShellEx\{e357fccd-a995-4576-b01f-234630154e96}" ""
    ${If} $R0 == "{D94A2701-5255-5354-5044-465052455631}"
      DeleteRegKey HKCU "Software\Classes\.pdf\ShellEx\{e357fccd-a995-4576-b01f-234630154e96}"
    ${EndIf}
    ReadRegStr $R0 HKCU "Software\Classes\.pdf\ShellEx\{8895b1c6-b41f-4c1c-a562-0d564250836f}" ""
    ${If} $R0 == "{D94A2701-5255-5354-5044-465052455631}"
      DeleteRegKey HKCU "Software\Classes\.pdf\ShellEx\{8895b1c6-b41f-4c1c-a562-0d564250836f}"
    ${EndIf}

    System::Call "shell32::SHChangeNotify(i 0x08000000, i 0x1000, p 0, p 0)"
  ${EndIf}
!macroend

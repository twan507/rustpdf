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

!define MUI_WELCOMEPAGE_TITLE "Welcome to RustPDF Setup"
!define MUI_WELCOMEPAGE_TEXT "Setup will install RustPDF on your computer.$\r$\n$\r$\n• Crisp PDF viewer & native text/object editor$\r$\n• CAD annotations, measurements & PKI signing$\r$\n• Windows Explorer preview & .pdf file integration$\r$\n$\r$\nClick Next to continue."

!macro NSIS_HOOK_PREFINISHPAGE
  !define MUI_FINISHPAGE_TITLE "RustPDF is ready to use"
  !define MUI_FINISHPAGE_TEXT "RustPDF ${VERSION} has been installed on your computer.$\r$\n$\r$\nClick Finish to close Setup."
  !define MUI_FINISHPAGE_LINK "Visit RustPDF on GitHub"
  !define MUI_FINISHPAGE_LINK_LOCATION "https://github.com/twan507/rustpdf"
  !define MUI_FINISHPAGE_LINK_COLOR "D94A27"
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

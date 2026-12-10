; RustPDF NSIS installer hooks — Windows 10/11 Default PDF Association & Explorer Preview registration
; Included automatically by Tauri v2 NSIS bundler via bundle.windows.nsis.installerHooks.

!macro NSIS_HOOK_POSTINSTALL
  ; 1. Clean RustPDF.Document ProgID with custom document icon
  WriteRegStr SHCTX "Software\Classes\RustPDF.Document" "" "PDF Document (RustPDF)"
  WriteRegStr SHCTX "Software\Classes\RustPDF.Document" "FriendlyTypeName" "PDF Document (RustPDF)"
  WriteRegStr SHCTX "Software\Classes\RustPDF.Document\DefaultIcon" "" "$\"$INSTDIR\icons\rustpdf-doc.ico$\",0"
  WriteRegStr SHCTX "Software\Classes\RustPDF.Document\shell" "" "open"
  WriteRegStr SHCTX "Software\Classes\RustPDF.Document\shell\open" "" "Open with RustPDF"
  WriteRegStr SHCTX "Software\Classes\RustPDF.Document\shell\open" "FriendlyAppName" "RustPDF"
  WriteRegStr SHCTX "Software\Classes\RustPDF.Document\shell\open\command" "" "$\"$INSTDIR\${MAINBINARYNAME}.exe$\" $\"%1$\""

  ; 2. Register Applications\rustpdf.exe handler
  WriteRegStr SHCTX "Software\Classes\Applications\${MAINBINARYNAME}.exe" "FriendlyAppName" "RustPDF"
  WriteRegStr SHCTX "Software\Classes\Applications\${MAINBINARYNAME}.exe\DefaultIcon" "" "$\"$INSTDIR\icons\rustpdf-doc.ico$\",0"
  WriteRegStr SHCTX "Software\Classes\Applications\${MAINBINARYNAME}.exe\SupportedTypes" ".pdf" ""
  WriteRegStr SHCTX "Software\Classes\Applications\${MAINBINARYNAME}.exe\shell\open\command" "" "$\"$INSTDIR\${MAINBINARYNAME}.exe$\" $\"%1$\""

  ; 3. Register .pdf class metadata & OpenWithProgids
  WriteRegStr SHCTX "Software\Classes\.pdf" "" "RustPDF.Document"
  WriteRegStr SHCTX "Software\Classes\.pdf" "Content Type" "application/pdf"
  WriteRegStr SHCTX "Software\Classes\.pdf" "PerceivedType" "document"
  WriteRegStr SHCTX "Software\Classes\.pdf\OpenWithProgids" "RustPDF.Document" ""

  ; 4. Register Windows 10/11 Default Programs Capabilities & RegisteredApplications
  WriteRegStr SHCTX "Software\RustPDF\Capabilities" "ApplicationName" "RustPDF"
  WriteRegStr SHCTX "Software\RustPDF\Capabilities" "ApplicationDescription" "RustPDF — Native PDF Viewer, Editor & CAD Markup Suite"
  WriteRegStr SHCTX "Software\RustPDF\Capabilities" "ApplicationIcon" "$\"$INSTDIR\${MAINBINARYNAME}.exe$\",0"
  WriteRegStr SHCTX "Software\RustPDF\Capabilities\FileAssociations" ".pdf" "RustPDF.Document"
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
    DeleteRegKey SHCTX "Software\Classes\Applications\${MAINBINARYNAME}.exe"
    DeleteRegValue SHCTX "Software\Classes\.pdf\OpenWithProgids" "RustPDF.Document"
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
    DeleteRegKey HKCU "Software\Classes\Applications\${MAINBINARYNAME}.exe"
    DeleteRegValue HKCU "Software\Classes\.pdf\OpenWithProgids" "RustPDF.Document"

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

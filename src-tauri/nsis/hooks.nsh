!macro NSIS_HOOK_PREINSTALL
  ; Default installation to D:\VoiceClean whenever D:\ exists to avoid occupying C:\ drive space
  Push $0
  StrCpy $0 $INSTDIR 2
  StrCmp $0 "C:" 0 +3
    IfFileExists "D:\*.*" 0 +2
      StrCpy $INSTDIR "D:\VoiceClean"
  Pop $0
!macroend

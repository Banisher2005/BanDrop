!macro NSIS_HOOK_POSTINSTALL
  ; Configure Windows Defender Firewall rules for local Wi-Fi Drop + mDNS across Private, Public, and Domain profiles.
  DetailPrint "Configuring Windows Firewall for local Wi-Fi Drop..."
  nsExec::Exec '"$SYSDIR\netsh.exe" advfirewall firewall delete rule name="BanDrop Local Wi-Fi"'
  Pop $0
  nsExec::Exec '"$SYSDIR\netsh.exe" advfirewall firewall delete rule name="BanDrop Local Wi-Fi (mDNS)"'
  Pop $0
  nsExec::Exec '"$SYSDIR\netsh.exe" advfirewall firewall add rule name="BanDrop Local Wi-Fi" dir=in action=allow program="$INSTDIR\BanDrop.exe" enable=yes profile=private,public,domain protocol=TCP'
  Pop $0
  nsExec::Exec '"$SYSDIR\netsh.exe" advfirewall firewall add rule name="BanDrop Local Wi-Fi (mDNS)" dir=in action=allow program="$INSTDIR\BanDrop.exe" enable=yes profile=private,public,domain protocol=UDP'
  Pop $0

  ; Do not show interactive dialogs during silent/unattended setup.
  IfSilent _bandrop_postinstall_done

  ; Check whether Apple Mobile Device Service (usbmuxd) is already present on this PC.
  nsExec::Exec '"$SYSDIR\sc.exe" query "Apple Mobile Device Service"'
  Pop $0
  IntCmp $0 0 _bandrop_postinstall_done

  MessageBox MB_YESNO|MB_ICONQUESTION \
    "BanDrop is installed and Wi-Fi Drop works right away.$\r$\n$\r$\nTo also transfer photos and documents over a USB cable, Windows needs Apple's free USB driver (Apple Devices).$\r$\n$\r$\nInstall Apple Devices automatically now?" \
    IDNO _bandrop_postinstall_done

  DetailPrint "Installing Apple Devices for USB iPhone support..."
  nsExec::Exec 'cmd.exe /C winget install --id 9NP83LWLPZ9K --source msstore --accept-package-agreements --accept-source-agreements'
  Pop $0
  IntCmp $0 0 _bandrop_postinstall_done

  ; Fallback if winget is unavailable: open the official Apple Devices Microsoft Store page directly.
  ExecShell "open" "ms-windows-store://pdp/?ProductId=9NP83LWLPZ9K"

  _bandrop_postinstall_done:
!macroend

!macro NSIS_HOOK_POSTUNINSTALL
  nsExec::Exec '"$SYSDIR\netsh.exe" advfirewall firewall delete rule name="BanDrop Local Wi-Fi"'
  Pop $0
  nsExec::Exec '"$SYSDIR\netsh.exe" advfirewall firewall delete rule name="BanDrop Local Wi-Fi (mDNS)"'
  Pop $0
!macroend

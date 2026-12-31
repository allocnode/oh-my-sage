; Tauri includes this file before MUI_LANGUAGE defines the language symbols.
LangString SageWelcomeTitle 1033 "Install Oh My Sage"
LangString SageWelcomeTitle 2052 "安装 Oh My Sage"
LangString SageWelcomeText 1033 "Tell your assistant how you want your Xiaomi Home automations to work.$\r$\n$\r$\n“Turn off the hallway light after five minutes. If someone walks by, restart the timer.”$\r$\n$\r$\nTry the example first or connect your hub."
LangString SageWelcomeText 2052 "想改米家极客版的自动化，直接告诉助手就行。$\r$\n$\r$\n“走廊灯过 5 分钟再关，路过就重新计时。”$\r$\n$\r$\n装好后，可以先试试示例，或连接米家中枢。"
LangString SageFinishTitle 1033 "Oh My Sage is ready"
LangString SageFinishTitle 2052 "Oh My Sage 已安装"
LangString SageFinishText 1033 "On first launch, choose this computer or your NAS. If you saved a connection earlier, Oh My Sage will try to reconnect."
LangString SageFinishText 2052 "首次打开时，可以选择在这台电脑上运行，也可以连接家里的 NAS。如果之前保存过连接，Oh My Sage 会尝试自动重连。"

SetFont /LANG=2052 "Microsoft YaHei UI" 9
!define MUI_HEADERIMAGE_RIGHT
!define MUI_WELCOMEPAGE_TITLE "$(SageWelcomeTitle)"
!define MUI_WELCOMEPAGE_TEXT "$(SageWelcomeText)"
!define MUI_FINISHPAGE_TITLE "$(SageFinishTitle)"
!define MUI_FINISHPAGE_TEXT "$(SageFinishText)"

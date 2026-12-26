; The window of the installer: petrol ground, the steps on the left, and a stack of paper of which
; each step takes one sheet away (DESIGN.md section 12). `installer.nsi` includes this file after its
; pages. The uninstaller keeps the standard window.
;
; Everything is drawn when it is needed, at the scale of the screen, with the GDI+ of Windows. All
; places and sizes are pixels at 100 %. GDI+ wants floating point numbers in some places, and the
; System plugin only has integers, so those are written as their bits. That works because installers
; are 32-bit programs.

!include nsDialogs.nsh
!include WinMessages.nsh

; Colours of section 15.3. GDI+ wants them as ARGB, GDI as BGR, and NSIS as RGB.
!define UI_GROUND 0xFF0F3B45
!define UI_GROUND_BGR 0x00453B0F
!define UI_GROUND_RGB 0F3B45
!define UI_GROUND_SELECTED 0xFF1B5461
!define UI_GROUND_FOREGROUND 0xFFE6F2F2
!define UI_GROUND_FOREGROUND_BGR 0x00F2F2E6
!define UI_GROUND_MUTED 0xFFA5C6CA
!define UI_GROUND_MUTED_BGR 0x00CAC6A5
!define UI_PAPER 0xFFFFFFFF
!define UI_PAPER_RGB FFFFFF
!define UI_PAPER_SECOND 0xFFBCD2D3
!define UI_PAPER_THIRD 0xFF7FA3A8
!define UI_INK_BGR 0x002C2711
!define UI_INK_RGB 11272C
!define UI_MUTED_RGB 46606A
!define UI_DESTRUCTIVE_RGB B3261E
!define UI_INPUT 0xFF6F888D
!define UI_TRACK 0xFFDBE6E6
!define UI_EDGE_BGR 0x00C6C4B4
!define UI_FEATHER_FROM 0xFF1F7FD1
!define UI_FEATHER_TO 0xFF25834D

!define UI_WIDTH 640
!define UI_HEIGHT 388
; The sheet in front, and the page inside of it
!define UI_SHEET_X 188
!define UI_SHEET_Y 28
!define UI_SHEET_W 440
!define UI_SHEET_H 348
!define UI_PAGE_X 220
!define UI_PAGE_Y 58
!define UI_PAGE_W 376
!define UI_PAGE_H 292

!define UI_BITMAP_STYLE 0x5400000E ; WS_CHILD | WS_VISIBLE | WS_CLIPSIBLINGS | SS_BITMAP
!define UI_LABEL_STYLE 0x54000080  ; WS_CHILD | WS_VISIBLE | WS_CLIPSIBLINGS | SS_NOPREFIX
!define UI_BUTTON_STYLE 0x54010080 ; WS_CHILD | WS_VISIBLE | WS_CLIPSIBLINGS | WS_TABSTOP | BS_BITMAP

Var UiDpi
Var UiGdiplus
Var UiFontText
Var UiFontSmall
Var UiFontStrong
Var UiFontName
Var UiFontTitle
Var UiFontPercent

; What is being drawn
Var UiCanvas
Var UiCanvasBitmap
Var UiCanvasBefore
Var UiCanvasGraphics

; The picture behind everything, and its step: 0 to 2, or 3 for an update without questions
Var UiFrame
Var UiFrameStep

; The pill that is drawn next, and its size
Var UiPillText
Var UiPillQuiet
Var UiPillWidth
Var UiPillBitmap
Var UiPillControl

Var UiPage
Var UiTitle
Var UiField
Var UiDesktopCheckbox
Var UiWarning
Var UiOpenButton
Var UiPercent
Var UiTrack
Var UiFill
Var UiProgress

; What is installed already: "" for nothing, "older", "same" or "newer"
Var UiExisting
Var UiDesktopShortcut
Var UiOpen
; 1 on the last page, where closing the window does not cancel anything
Var UiFinished

!macro UiScale value out
  IntOp ${out} ${value} * $UiDpi
  IntOp ${out} ${out} / 96
!macroend
!define UiScale "!insertmacro UiScale"

!macro UiCreateFont out face pixels weight
  ${UiScale} ${pixels} $0
  System::Call 'gdi32::CreateFontW(i -$0, i 0, i 0, i 0, i ${weight}, i 0, i 0, i 0, i 1, i 0, i 0, i 5, i 0, w "${face}") p .s'
  Pop ${out}
!macroend

; ---- Drawing. These use $0 to $9 and $R0 to $R2.

!macro UiCanvasBegin width height color
  StrCpy $0 ${width}
  StrCpy $1 ${height}
  StrCpy $2 ${color}
  Call UiCanvasBegin
!macroend
!define UiCanvasBegin "!insertmacro UiCanvasBegin"

; A picture without transparency, because controls would show text of GDI in others as holes.
Function UiCanvasBegin
  ${UiScale} $0 $3
  ${UiScale} $1 $4
  IntOp $4 0 - $4 ; from top to bottom
  System::Call '*(i 40, i r3, i r4, &i2 1, &i2 24, i 0, i 0, i 0, i 0, i 0, i 0) p .r5'
  System::Call 'gdi32::CreateDIBSection(p 0, p r5, i 0, *p .r6, p 0, i 0) p .r7'
  System::Free $5
  StrCpy $UiCanvasBitmap $7
  System::Call 'gdi32::CreateCompatibleDC(p 0) p .r8'
  StrCpy $UiCanvas $8
  System::Call 'gdi32::SelectObject(p r8, p r7) p .r9'
  StrCpy $UiCanvasBefore $9
  System::Call 'gdiplus::GdipCreateFromHDC(p r8, *p .r9)'
  StrCpy $UiCanvasGraphics $9
  System::Call 'gdiplus::GdipSetSmoothingMode(p r9, i 4)'
  System::Call 'gdiplus::GdipSetInterpolationMode(p r9, i 7)'
  System::Call 'gdiplus::GdipSetPixelOffsetMode(p r9, i 4)'
  System::Call 'gdiplus::GdipGraphicsClear(p r9, i r2)'
  StrCpy $0 0
  StrCpy $1 0
  StrCpy $2 96
  Call UiCanvasUnits
FunctionEnd

; Puts the place ($0, $1) at the origin, and makes $2 units as long as 96 pixels at 100 %.
Function UiCanvasUnits
  ${UiScale} $0 $3
  ${UiScale} $1 $4
  IntOp $5 $3 + $UiDpi
  IntOp $6 $4 + $UiDpi
  System::Call '*(i 0, i 0, i r2, i r2) p .r7'
  System::Call '*(i r3, i r4, i r5, i r4, i r3, i r6) p .r8'
  System::Call 'gdiplus::GdipCreateMatrix3I(p r7, p r8, *p .r9)'
  System::Call 'gdiplus::GdipSetWorldTransform(p $UiCanvasGraphics, p r9)'
  System::Call 'gdiplus::GdipDeleteMatrix(p r9)'
  System::Free $7
  System::Free $8
FunctionEnd

; `color` is ARGB, or "feather" for the blue and green of the hummingbird.
!macro UiCanvasRound x y width height diameter color
  StrCpy $0 ${x}
  StrCpy $1 ${y}
  StrCpy $2 ${width}
  StrCpy $3 ${height}
  StrCpy $4 ${diameter}
  StrCpy $5 ${color}
  Call UiCanvasRound
!macroend
!define UiCanvasRound "!insertmacro UiCanvasRound"

Function UiCanvasRound
  IntOp $6 $0 + $2
  IntOp $6 $6 - $4
  IntOp $7 $1 + $3
  IntOp $7 $7 - $4
  System::Call 'gdiplus::GdipCreatePath(i 0, *p .r8)'
  ; From 180, 270, 0 and 90 degrees, 90 degrees each
  System::Call 'gdiplus::GdipAddPathArcI(p r8, i r0, i r1, i r4, i r4, i 0x43340000, i 0x42B40000)'
  System::Call 'gdiplus::GdipAddPathArcI(p r8, i r6, i r1, i r4, i r4, i 0x43870000, i 0x42B40000)'
  System::Call 'gdiplus::GdipAddPathArcI(p r8, i r6, i r7, i r4, i r4, i 0, i 0x42B40000)'
  System::Call 'gdiplus::GdipAddPathArcI(p r8, i r0, i r7, i r4, i r4, i 0x42B40000, i 0x42B40000)'
  System::Call 'gdiplus::GdipClosePathFigure(p r8)'
  ${If} $5 == "feather"
    IntOp $6 $0 + $2
    System::Call '*(i r0, i 0) p .r7'
    System::Call '*(i r6, i 0) p .r6'
    System::Call 'gdiplus::GdipCreateLineBrushI(p r7, p r6, i ${UI_FEATHER_FROM}, i ${UI_FEATHER_TO}, i 1, *p .r9)'
    System::Free $6
    System::Free $7
  ${Else}
    System::Call 'gdiplus::GdipCreateSolidFill(i r5, *p .r9)'
  ${EndIf}
  System::Call 'gdiplus::GdipFillPath(p $UiCanvasGraphics, p r9, p r8)'
  System::Call 'gdiplus::GdipDeleteBrush(p r9)'
  System::Call 'gdiplus::GdipDeletePath(p r8)'
FunctionEnd

; `logo.png` is only the bird, which is white and needs a dark ground. `icon.png` has its own.
!macro UiCanvasPicture file x y width height
  System::Call 'gdiplus::GdipLoadImageFromFile(w "$PLUGINSDIR\${file}", *p .r0)'
  System::Call 'gdiplus::GdipDrawImageRectI(p $UiCanvasGraphics, p r0, i ${x}, i ${y}, i ${width}, i ${height})'
  System::Call 'gdiplus::GdipDisposeImage(p r0)'
!macroend
!define UiCanvasPicture "!insertmacro UiCanvasPicture"

; Lines of an icon, whose grid of 24 has 48 units here. `points` are "i x, i y, ...".
!macro UiCanvasLines count points color
  System::Call '*(${points}) p .r0'
  System::Call 'gdiplus::GdipCreatePen1(i ${color}, i 0x40400000, i 0, *p .r1)' ; 3 units wide
  System::Call 'gdiplus::GdipSetPenStartCap(p r1, i 2)'
  System::Call 'gdiplus::GdipSetPenEndCap(p r1, i 2)'
  System::Call 'gdiplus::GdipSetPenLineJoin(p r1, i 2)'
  System::Call 'gdiplus::GdipDrawLinesI(p $UiCanvasGraphics, p r1, p r0, i ${count})'
  System::Call 'gdiplus::GdipDeletePen(p r1)'
  System::Free $0
!macroend
!define UiCanvasLines "!insertmacro UiCanvasLines"

; In the middle of the height, and with `flags` 1 also of the width
!macro UiCanvasText text font color x y width height flags
  Push "${text}"
  StrCpy $0 ${x}
  StrCpy $1 ${y}
  StrCpy $2 ${width}
  StrCpy $3 ${height}
  StrCpy $4 ${font}
  StrCpy $5 ${color}
  IntOp $6 ${flags} | 0x824 ; DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX
  Call UiCanvasText
!macroend
!define UiCanvasText "!insertmacro UiCanvasText"

Function UiCanvasText
  Pop $R2
  IntOp $2 $0 + $2
  IntOp $3 $1 + $3
  ${UiScale} $0 $0
  ${UiScale} $1 $1
  ${UiScale} $2 $2
  ${UiScale} $3 $3
  System::Call 'gdiplus::GdipFlush(p $UiCanvasGraphics, i 1)'
  System::Call '*(i r0, i r1, i r2, i r3) p .r7'
  System::Call 'gdi32::SelectObject(p $UiCanvas, p r4) p .r8'
  System::Call 'gdi32::SetBkMode(p $UiCanvas, i 1)'
  System::Call 'gdi32::SetTextColor(p $UiCanvas, i r5)'
  System::Call 'user32::DrawTextW(p $UiCanvas, w R2, i -1, p r7, i r6)'
  System::Call 'gdi32::SelectObject(p $UiCanvas, p r8)'
  System::Free $7
FunctionEnd

; The picture is in $UiCanvasBitmap then.
Function UiCanvasEnd
  System::Call 'gdiplus::GdipDeleteGraphics(p $UiCanvasGraphics)'
  System::Call 'gdi32::SelectObject(p $UiCanvas, p $UiCanvasBefore)'
  System::Call 'gdi32::DeleteDC(p $UiCanvas)'
FunctionEnd

; ---- Controls

; Gives a control a new picture and deletes the one it had.
!macro UiSetPicture control bitmap
  SendMessage ${control} 0x172 0 ${bitmap} $0 ; STM_SETIMAGE, IMAGE_BITMAP
  ${If} $0 P<> 0
    System::Call 'gdi32::DeleteObject(p r0)'
  ${EndIf}
!macroend

; A control on any window. `style` includes WS_CHILD.
!macro UiCreate out parent class style text x y width height
  Push "${text}"
  ${UiScale} ${x} $0
  ${UiScale} ${y} $1
  ${UiScale} ${width} $2
  ${UiScale} ${height} $3
  System::Call 'user32::CreateWindowExW(i 0, w "${class}", w s, i ${style}, i r0, i r1, i r2, i r3, p ${parent}, p 0, p 0, p 0) p .s'
  Pop ${out}
!macroend
!define UiCreate "!insertmacro UiCreate"

!macro UiLabel out parent text font color x y width height
  ${UiCreate} ${out} ${parent} "STATIC" ${UI_LABEL_STYLE} "${text}" ${x} ${y} ${width} ${height}
  SendMessage ${out} ${WM_SETFONT} ${font} 0
  SetCtlColors ${out} "${color}" "${UI_PAPER_RGB}"
!macroend
!define UiLabel "!insertmacro UiLabel"

; Draws the pill with $UiPillText. Its width follows from the text.
Function UiPillDraw
  System::Call 'user32::GetDC(p 0) p .r0'
  System::Call 'gdi32::SelectObject(p r0, p $UiFontStrong) p .r1'
  System::Call '*(i 0, i 0) p .r2'
  StrLen $3 $UiPillText
  System::Call 'gdi32::GetTextExtentPoint32W(p r0, w "$UiPillText", i r3, p r2)'
  System::Call '*$2(i .r4)'
  System::Free $2
  System::Call 'gdi32::SelectObject(p r0, p r1)'
  System::Call 'user32::ReleaseDC(p 0, p r0)'
  IntOp $4 $4 * 96
  IntOp $4 $4 / $UiDpi
  ; A multiple of 4 is a whole number of pixels at 125 % and 150 % too.
  IntOp $UiPillWidth $4 + 48
  IntOp $UiPillWidth $UiPillWidth / 4
  IntOp $UiPillWidth $UiPillWidth * 4

  ${UiCanvasBegin} $UiPillWidth 40 ${UI_PAPER}
  ${If} $UiPillQuiet = 1
    ${UiCanvasRound} 0 0 $UiPillWidth 40 40 ${UI_INPUT}
    IntOp $R0 $UiPillWidth - 2
    ${UiCanvasRound} 1 1 $R0 38 38 ${UI_PAPER}
    ${UiCanvasText} "$UiPillText" $UiFontStrong ${UI_INK_BGR} 0 0 $UiPillWidth 40 1
  ${Else}
    ${UiCanvasRound} 0 0 $UiPillWidth 40 40 ${UI_GROUND}
    ${UiCanvasText} "$UiPillText" $UiFontStrong ${UI_GROUND_FOREGROUND_BGR} 0 0 $UiPillWidth 40 1
  ${EndIf}
  Call UiCanvasEnd
  StrCpy $UiPillBitmap $UiCanvasBitmap
FunctionEnd

; Makes a button look like the pill that was drawn last. Buttons have a frame, and the edge of a
; region is rough, so the button only shows what is inside of the edge. The edge itself is in the
; same picture behind it.
!macro UiPillButton button
  SendMessage ${button} 0xF7 0 $UiPillBitmap ; BM_SETIMAGE, IMAGE_BITMAP
  ${UiScale} 2 $0
  ${UiScale} $UiPillWidth $1
  ${UiScale} 40 $2
  IntOp $1 $1 - $0
  IntOp $2 $2 - $0
  IntOp $3 $2 - $0
  IntOp $1 $1 + 1
  IntOp $2 $2 + 1
  System::Call 'gdi32::CreateRoundRectRgn(i r0, i r0, i r1, i r2, i r3, i r3) p .r4'
  System::Call 'user32::SetWindowRgn(p ${button}, p r4, i 1)'
!macroend

; A pill on a page of nsDialogs, whose right edge is at `right`. $UiPillWidth is its width then.
!macro UiPill out parent text quiet right y callback
  StrCpy $UiPillText "${text}"
  StrCpy $UiPillQuiet ${quiet}
  Call UiPillDraw
  IntOp $R1 ${right} - $UiPillWidth
  ${UiCreate} $R2 ${parent} "STATIC" ${UI_BITMAP_STYLE} "" $R1 ${y} $UiPillWidth 40
  SendMessage $R2 0x172 0 $UiPillBitmap
  ${UiScale} $R1 $0
  ${UiScale} ${y} $1
  ${UiScale} $UiPillWidth $2
  ${UiScale} 40 $3
  nsDialogs::CreateControl BUTTON ${UI_BUTTON_STYLE} 0 $0 $1 $2 $3 "${text}"
  Pop $UiPillControl
  !insertmacro UiPillButton $UiPillControl
  System::Call 'user32::SetWindowPos(p $R2, p 1, i 0, i 0, i 0, i 0, i 0x13)' ; HWND_BOTTOM
  ${NSD_OnClick} $UiPillControl ${callback}
  StrCpy ${out} $UiPillControl ; last, because everything above uses the registers
!macroend
!define UiPill "!insertmacro UiPill"

; ---- The frame

Function UiInit
  InitPluginsDir
  File "/oname=$PLUGINSDIR\logo.png" "${TAURIDIR}\installer\logo.png"
  File "/oname=$PLUGINSDIR\icon.png" "${TAURIDIR}\installer\icon.png"
  System::Call '*(i 1, p 0, i 0, i 0) p .r0'
  System::Call 'gdiplus::GdiplusStartup(*p .r1, p r0, p 0)'
  StrCpy $UiGdiplus $1
  System::Free $0

  System::Call 'user32::GetDpiForWindow(p $HWNDPARENT) i .s'
  Pop $UiDpi
  ${If} $UiDpi < 96
    StrCpy $UiDpi 96
  ${EndIf}
  ; Everything keeps its size on a screen with another scale, because pictures would not follow.
  System::Call 'user32::SetDialogDpiChangeBehavior(p $HWNDPARENT, i 1, i 1)'

  !insertmacro UiCreateFont $UiFontText "$(uiFont)" 14 400
  !insertmacro UiCreateFont $UiFontSmall "$(uiFont)" 13 400
  !insertmacro UiCreateFont $UiFontStrong "$(uiFontStrong)" 14 600
  !insertmacro UiCreateFont $UiFontName "Segoe UI Semibold" 17 600
  !insertmacro UiCreateFont $UiFontTitle "$(uiFontStrong)" 24 600
  !insertmacro UiCreateFont $UiFontPercent "Segoe UI Semibold" 60 600

  ; The controls of the standard window do their work from outside of this one.
  System::Call 'user32::GetWindow(p $HWNDPARENT, i 5) p .r0' ; GW_CHILD
  ${DoWhile} $0 P<> 0
    System::Call 'user32::SetWindowPos(p r0, p 0, i -20000, i 0, i 0, i 0, i 0x95)' ; also hides it
    System::Call 'user32::GetWindowLongW(p r0, i -16) i .r1'
    IntOp $1 $1 & 0xFFFEFFFF ; not WS_TABSTOP
    System::Call 'user32::SetWindowLongW(p r0, i -16, i r1)'
    System::Call 'user32::GetWindow(p r0, i 2) p .r0' ; GW_HWNDNEXT
  ${Loop}
  ; Pages are created where this one is.
  GetDlgItem $0 $HWNDPARENT 1018
  ${UiScale} ${UI_PAGE_X} $1
  ${UiScale} ${UI_PAGE_Y} $2
  ${UiScale} ${UI_PAGE_W} $3
  ${UiScale} ${UI_PAGE_H} $4
  System::Call 'user32::SetWindowPos(p r0, p 0, i r1, i r2, i r3, i r4, i 0x14)'

  ; The title bar in the colour of the ground, without a name and icon. Windows 10 ignores the
  ; colours and shows a dark one.
  System::Call 'dwmapi::DwmSetWindowAttribute(p $HWNDPARENT, i 20, *i 1, i 4)' ; dark mode
  System::Call 'dwmapi::DwmSetWindowAttribute(p $HWNDPARENT, i 34, *i ${UI_GROUND_BGR}, i 4)' ; border
  System::Call 'dwmapi::DwmSetWindowAttribute(p $HWNDPARENT, i 35, *i ${UI_GROUND_BGR}, i 4)' ; title bar
  System::Call '*(i 3, i 3) p .r0' ; WTNCA_NODRAWCAPTION | WTNCA_NODRAWICON
  System::Call 'uxtheme::SetWindowThemeAttribute(p $HWNDPARENT, i 1, p r0, i 8)'
  System::Free $0
  SetCtlColors $HWNDPARENT "" "${UI_GROUND_RGB}"

  ; The new size, with the middle where it was
  System::Call '*(i 0, i 0, i 0, i 0) p .r9'
  System::Call 'user32::GetClientRect(p $HWNDPARENT, p r9)'
  System::Call '*$9(i, i, i .r5, i .r6)'
  System::Call 'user32::GetWindowRect(p $HWNDPARENT, p r9)'
  System::Call '*$9(i .r1, i .r2, i .r3, i .r4)'
  System::Free $9
  IntOp $3 $3 - $1
  IntOp $4 $4 - $2
  ${UiScale} ${UI_WIDTH} $7
  ${UiScale} ${UI_HEIGHT} $8
  IntOp $5 $7 - $5
  IntOp $6 $8 - $6
  IntOp $3 $3 + $5
  IntOp $4 $4 + $6
  IntOp $5 $5 / 2
  IntOp $6 $6 / 2
  IntOp $1 $1 - $5
  IntOp $2 $2 - $6
  System::Call 'user32::SetWindowPos(p $HWNDPARENT, p 0, i r1, i r2, i r3, i r4, i 0x14)'

  ${UiCreate} $UiFrame $HWNDPARENT "STATIC" ${UI_BITMAP_STYLE} "" 0 0 ${UI_WIDTH} ${UI_HEIGHT}
  StrCpy $UiFrameStep -1
FunctionEnd

!macro UiFrameStep index y text
  ${If} $R3 = ${index}
    ${UiCanvasRound} 12 ${y} 164 36 36 ${UI_GROUND_SELECTED}
    StrCpy $R4 ${UI_GROUND_FOREGROUND}
    StrCpy $R5 ${UI_GROUND_FOREGROUND_BGR}
    StrCpy $R6 $UiFontStrong
  ${Else}
    StrCpy $R4 ${UI_GROUND_MUTED}
    StrCpy $R5 ${UI_GROUND_MUTED_BGR}
    StrCpy $R6 $UiFontText
  ${EndIf}
  ${UiCanvasText} "${text}" $R6 $R5 50 ${y} 120 36 0
  ; 48 units are 16 pixels
  StrCpy $0 24
  IntOp $1 ${y} + 10
  StrCpy $2 288
  Call UiCanvasUnits
!macroend

!macro UiFrameStepEnd
  StrCpy $0 0
  StrCpy $1 0
  StrCpy $2 96
  Call UiCanvasUnits
!macroend

!macro UiIconDownload
  ${UiCanvasLines} 2 "i 24, i 8, i 24, i 30" $R4
  ${UiCanvasLines} 3 "i 14, i 20, i 24, i 30, i 34, i 20" $R4
  ${UiCanvasLines} 2 "i 10, i 40, i 38, i 40" $R4
!macroend

; Shows the step in $R3.
Function UiFrameShow
  ${If} $R3 = $UiFrameStep
    Return
  ${EndIf}
  StrCpy $UiFrameStep $R3
  ${UiCanvasBegin} ${UI_WIDTH} ${UI_HEIGHT} ${UI_GROUND}
  ${UiCanvasPicture} logo.png 22 2 32 28
  ${UiCanvasText} "${PRODUCTNAME}" $UiFontName ${UI_GROUND_FOREGROUND_BGR} 63 0 120 32 0
  ${UiCanvasText} "${VERSION}" $UiFontSmall ${UI_GROUND_MUTED_BGR} 24 350 150 24 0
  ${If} $R3 = 3
    !insertmacro UiFrameStep 3 44 "$(uiStepUpdate)"
    !insertmacro UiIconDownload
    !insertmacro UiFrameStepEnd
  ${Else}
    !insertmacro UiFrameStep 0 44 "$(uiStepLocation)"
    ${UiCanvasLines} 8 "i 6, i 24, i 6, i 38, i 42, i 38, i 42, i 14, i 23, i 14, i 19, i 10, i 6, i 10, i 6, i 24" $R4
    !insertmacro UiFrameStepEnd
    !insertmacro UiFrameStep 1 84 "$(uiStepInstall)"
    !insertmacro UiIconDownload
    !insertmacro UiFrameStepEnd
    !insertmacro UiFrameStep 2 124 "$(uiStepDone)"
    ${UiCanvasLines} 3 "i 10, i 25, i 19, i 34, i 38, i 15" $R4
    !insertmacro UiFrameStepEnd
  ${EndIf}
  ${If} $R3 = 0
    ${UiCanvasRound} 210 10 396 100 32 ${UI_PAPER_THIRD}
  ${EndIf}
  ${If} $R3 < 2
    ${UiCanvasRound} 199 19 418 100 32 ${UI_PAPER_SECOND}
  ${EndIf}
  ${UiCanvasRound} ${UI_SHEET_X} ${UI_SHEET_Y} ${UI_SHEET_W} ${UI_SHEET_H} 32 ${UI_PAPER}
  Call UiCanvasEnd
  !insertmacro UiSetPicture $UiFrame $UiCanvasBitmap
  System::Call 'user32::SetWindowPos(p $UiFrame, p 1, i 0, i 0, i 0, i 0, i 0x13)' ; HWND_BOTTOM
FunctionEnd

; Takes the sheet in front away to the right, and shows the step in $R3 below it. Every picture is put
; together in memory, because windows that move leave traces of the ground.
Function UiNextSheet
  System::Call 'user32::SystemParametersInfoW(i 0x1042, i 0, *i .r0, i 0)' ; SPI_GETCLIENTAREAANIMATION
  ${If} $0 = 0
    Return
  ${EndIf}
  ; $1 to $4 is the place of the sheet, and $5 the width from there to the edge of the window.
  ${UiScale} ${UI_SHEET_X} $1
  ${UiScale} ${UI_SHEET_Y} $2
  ${UiScale} ${UI_SHEET_W} $3
  ${UiScale} ${UI_SHEET_H} $4
  ${UiScale} ${UI_WIDTH} $5
  IntOp $5 $5 - $1
  System::Call 'user32::GetDCEx(p $HWNDPARENT, p 0, i 2) p .R4' ; DCX_CACHE, which draws over controls

  ; $R5: what the sheet shows now, with its controls, and an edge, as the one below has its colour
  System::Call 'gdi32::CreateCompatibleDC(p R4) p .R5'
  System::Call 'gdi32::CreateCompatibleBitmap(p R4, i r3, i r4) p .R6'
  System::Call 'gdi32::SelectObject(p R5, p R6)'
  System::Call 'gdi32::BitBlt(p R5, i 0, i 0, i r3, i r4, p R4, i r1, i r2, i 0xCC0020)'
  System::Call 'gdi32::CreatePen(i 0, i 1, i ${UI_EDGE_BGR}) p .r7'
  System::Call 'gdi32::SelectObject(p R5, p r7) p .r8'
  System::Call 'gdi32::GetStockObject(i 5) p .r9' ; NULL_BRUSH
  System::Call 'gdi32::SelectObject(p R5, p r9)'
  ${UiScale} 32 $6
  System::Call 'gdi32::RoundRect(p R5, i 0, i 0, i r3, i r4, i r6, i r6)'
  System::Call 'gdi32::SelectObject(p R5, p r8)'
  System::Call 'gdi32::DeleteObject(p r7)'

  ; The window itself is in its next state already, but only shows that when it is drawn below.
  Push $1
  Push $2
  Push $3
  Push $4
  Push $5
  Push $6
  Push $R4
  Push $R5
  Push $R6
  FindWindow $0 "#32770" "" $HWNDPARENT
  System::Call 'user32::SetWindowPos(p r0, p 0, i 0, i 0, i 0, i 0, i 0x9F)' ; hidden, without drawing
  SendMessage $UiFrame ${WM_SETREDRAW} 0 0
  Call UiFrameShow
  SendMessage $UiFrame ${WM_SETREDRAW} 1 0
  Pop $R6
  Pop $R5
  Pop $R4
  Pop $6
  Pop $5
  Pop $4
  Pop $3
  Pop $2
  Pop $1
  System::Call 'user32::ValidateRect(p $UiFrame, p 0)'

  ; $R7: the frame. $R8: one picture of the film, which only is as large as what changes
  System::Call 'gdi32::CreateCompatibleDC(p R4) p .R7'
  System::Call 'gdi32::SelectObject(p R7, p $UiCanvasBitmap) p .r0'
  Push $0
  System::Call 'gdi32::CreateCompatibleDC(p R4) p .R8'
  System::Call 'gdi32::CreateCompatibleBitmap(p R4, i r5, i r4) p .R9'
  System::Call 'gdi32::SelectObject(p R8, p R9)'

  ; The steps on the left and the stack above change at once.
  IntOp $0 $2 + $4
  System::Call 'gdi32::BitBlt(p R4, i 0, i 0, i r1, i r0, p R7, i 0, i 0, i 0xCC0020)'
  System::Call 'gdi32::BitBlt(p R4, i r1, i 0, i r5, i r2, p R7, i r1, i 0, i 0xCC0020)'

  ; Fast at first, then slower: 1 - (1 - t)^2 of the way in 320 milliseconds, however fast the screen is
  System::Call 'kernel32::GetTickCount() i .R0'
  ${Do}
    System::Call 'kernel32::GetTickCount() i .r0'
    IntOp $0 $0 - $R0
    ${If} $0 > 320
      StrCpy $0 320
    ${EndIf}
    IntOp $7 320 - $0
    IntOp $7 $7 * $7
    IntOp $7 102400 - $7
    IntOp $7 $7 * $5
    IntOp $7 $7 / 102400
    System::Call 'gdi32::BitBlt(p R8, i 0, i 0, i r5, i r4, p R7, i r1, i r2, i 0xCC0020)'
    IntOp $8 $7 + $3
    IntOp $8 $8 + 1
    IntOp $9 $4 + 1
    System::Call 'gdi32::CreateRoundRectRgn(i r7, i 0, i r8, i r9, i r6, i r6) p .r8'
    System::Call 'gdi32::SelectClipRgn(p R8, p r8)'
    System::Call 'gdi32::DeleteObject(p r8)'
    System::Call 'gdi32::BitBlt(p R8, i r7, i 0, i r3, i r4, p R5, i 0, i 0, i 0xCC0020)'
    System::Call 'gdi32::SelectClipRgn(p R8, p 0)'
    System::Call 'gdi32::BitBlt(p R4, i r1, i r2, i r5, i r4, p R8, i 0, i 0, i 0xCC0020)'
    System::Call 'dwmapi::DwmFlush() i .r8' ; waits for the screen
    ${If} $8 <> 0
      Sleep 15
    ${EndIf}
  ${LoopUntil} $0 = 320

  Pop $0
  System::Call 'gdi32::SelectObject(p R7, p r0)'
  System::Call 'gdi32::DeleteDC(p R7)'
  System::Call 'gdi32::DeleteDC(p R8)'
  System::Call 'gdi32::DeleteObject(p R9)'
  System::Call 'gdi32::DeleteDC(p R5)'
  System::Call 'gdi32::DeleteObject(p R6)'
  System::Call 'user32::ReleaseDC(p $HWNDPARENT, p R4)'
  System::Call 'user32::RedrawWindow(p $HWNDPARENT, p 0, p 0, i 0x181)' ; now, with all controls
FunctionEnd

; An empty page of nsDialogs on the sheet
Function UiPageCreate
  nsDialogs::Create 1018
  Pop $UiPage
  System::Call 'user32::SetDialogDpiChangeBehavior(p $UiPage, i 1, i 1)'
  SetCtlColors $UiPage "" "${UI_PAPER_RGB}"
FunctionEnd

Function UiNext
  Pop $0
  System::Call 'user32::PostMessageW(p $HWNDPARENT, i ${WM_COMMAND}, p 1, p 0)'
FunctionEnd

; ---- First page: where, or what is there already

; Sets $UiExisting, $ExistingVersion and, for an MSI, $WixUninstallKey.
Function UiFindExisting
  StrCpy $UiExisting ""
  StrCpy $ExistingVersion ""
  Call FindWixInstall
  StrCpy $WixUninstallKey $WixSearchResult
  ${If} $WixUninstallKey != ""
    ReadRegStr $ExistingVersion HKLM "$WixUninstallKey" "DisplayVersion"
  ${Else}
    ReadRegStr $0 SHCTX "${UNINSTKEY}" "UninstallString"
    ${If} $0 == ""
      Return
    ${EndIf}
    ReadRegStr $ExistingVersion SHCTX "${UNINSTKEY}" "DisplayVersion"
  ${EndIf}
  StrCpy $UiExisting "older"
  ${If} $ExistingVersion != ""
    nsis_tauri_utils::SemverCompare "${VERSION}" $ExistingVersion
    Pop $VersionCompareResult
    ${If} $VersionCompareResult = 0
      StrCpy $UiExisting "same"
    ${ElseIf} $VersionCompareResult = -1
      StrCpy $UiExisting "newer"
    ${EndIf}
  ${EndIf}
FunctionEnd

Function UiStartPage
  ${If} $PassiveMode = 1
    Abort
  ${EndIf}
  ${If} $UiDesktopShortcut == ""
    Call UiFindExisting
    ; Those who have removed the shortcut do not get it back.
    StrCpy $UiDesktopShortcut 1
    ${If} $UiExisting != ""
    ${AndIfNot} ${FileExists} "$DESKTOP\${PRODUCTNAME}.lnk"
      StrCpy $UiDesktopShortcut 0
    ${EndIf}
  ${EndIf}
  StrCpy $R3 0
  Call UiFrameShow
  Call UiPageCreate

  ${If} $UiExisting == "same"
    StrCpy $R8 "$(uiReinstallTitle)"
    StrCpy $R9 "$(uiReinstall)"
  ${ElseIf} $UiExisting == "older"
    StrCpy $R8 "$(uiUpdateTitle)"
    StrCpy $R9 "$(uiUpdate)"
  ${Else}
    StrCpy $R8 "$(uiInstallTitle)"
    StrCpy $R9 "$(uiInstall)"
  ${EndIf}
  ${UiLabel} $UiTitle $UiPage "$R8" $UiFontTitle ${UI_INK_RGB} 0 0 ${UI_PAGE_W} 34
  ${UiLabel} $0 $UiPage "$(uiLocation)" $UiFontSmall ${UI_MUTED_RGB} 0 52 ${UI_PAGE_W} 20

  ; The place of what is there already stays the same: there would be two of them.
  StrCpy $R7 ${UI_PAGE_W}
  ${If} $UiExisting == ""
  ${OrIf} $WixUninstallKey != ""
    ${UiPill} $0 $UiPage "$(uiChange)" 1 ${UI_PAGE_W} 78 UiChooseFolder
    IntOp $R7 ${UI_PAGE_W} - $UiPillWidth
    IntOp $R7 $R7 - 8
  ${EndIf}
  ${UiCanvasBegin} $R7 40 ${UI_PAPER}
  ${UiCanvasRound} 0 0 $R7 40 40 ${UI_INPUT}
  IntOp $R6 $R7 - 2
  ${UiCanvasRound} 1 1 $R6 38 38 ${UI_PAPER}
  Call UiCanvasEnd
  ${UiCreate} $R5 $UiPage "STATIC" ${UI_BITMAP_STYLE} "" 0 78 $R7 40
  SendMessage $R5 0x172 0 $UiCanvasBitmap
  IntOp $R6 $R7 - 32
  ${UiScale} 16 $0
  ${UiScale} 88 $1
  ${UiScale} $R6 $2
  ${UiScale} 20 $3
  ; WS_CHILD | WS_VISIBLE | WS_CLIPSIBLINGS | WS_TABSTOP | ES_READONLY | ES_AUTOHSCROLL
  nsDialogs::CreateControl EDIT 0x54010880 0 $0 $1 $2 $3 "$INSTDIR"
  Pop $UiField
  SendMessage $UiField ${WM_SETFONT} $UiFontSmall 0
  SetCtlColors $UiField "${UI_INK_RGB}" "${UI_PAPER_RGB}"
  System::Call 'user32::SetWindowPos(p $R5, p 1, i 0, i 0, i 0, i 0, i 0x13)'

  ${UiScale} 136 $1
  ${UiScale} ${UI_PAGE_W} $2
  ${UiScale} 24 $3
  nsDialogs::CreateControl BUTTON 0x54010003 0 0 $1 $2 $3 "$(createDesktop)" ; BS_AUTOCHECKBOX
  Pop $UiDesktopCheckbox
  SendMessage $UiDesktopCheckbox ${WM_SETFONT} $UiFontText 0
  SetCtlColors $UiDesktopCheckbox "${UI_INK_RGB}" "${UI_PAPER_RGB}"
  ${If} $UiDesktopShortcut = 1
    ${NSD_Check} $UiDesktopCheckbox
  ${EndIf}

  StrCpy $R8 ""
  ${If} $UiExisting == "newer"
    StrCpy $R8 "$(uiNewer)"
  ${EndIf}
  ${UiLabel} $UiWarning $UiPage "$R8" $UiFontText ${UI_DESTRUCTIVE_RGB} 0 176 ${UI_PAGE_W} 22

  ${UiPill} $R8 $UiPage "$R9" 0 ${UI_PAGE_W} 252 UiNext
  ${NSD_SetFocus} $R8
  nsDialogs::Show
FunctionEnd

Function UiChooseFolder
  Pop $0
  nsDialogs::SelectFolderDialog "$(uiLocation)" "$INSTDIR"
  Pop $0
  ${If} $0 == error
    Return
  ${EndIf}
  ${If} $0 != ""
    StrCpy $1 $0 1 -1
    ${If} $1 == "\"
      StrCpy $0 $0 -1
    ${EndIf}
    ${GetFileName} $0 $1
    ${If} $1 != "${PRODUCTNAME}"
      StrCpy $0 "$0\${PRODUCTNAME}"
    ${EndIf}
    StrCpy $INSTDIR $0
    ${NSD_SetText} $UiField $INSTDIR
    ${NSD_SetText} $UiWarning ""
  ${EndIf}
FunctionEnd

Function UiStartPageLeave
  ${NSD_GetState} $UiDesktopCheckbox $UiDesktopShortcut
  ClearErrors
  CreateDirectory $INSTDIR
  GetTempFileName $0 $INSTDIR
  ${If} ${Errors}
    ${NSD_SetText} $UiWarning "$(uiCannotWrite)"
    Abort
  ${EndIf}
  Delete $0
  ${If} $WixUninstallKey != ""
    ; Uninstalls the MSI, and stays on this page if the user has cancelled that.
    Call PageLeaveReinstall
  ${EndIf}
  StrCpy $R3 1
  Call UiNextSheet
FunctionEnd

; Without questions, only what has to happen before: see `PageReinstall`.
Function UiPassivePage
  ${If} $PassiveMode <> 1
    Abort
  ${EndIf}
  Call PageReinstall
FunctionEnd

; ---- Second page: progress

Function UiProgressPage
  StrCpy $UiPage $mui.InstFilesPage
  System::Call 'user32::SetDialogDpiChangeBehavior(p $UiPage, i 1, i 1)'
  SetCtlColors $UiPage "" "${UI_PAPER_RGB}"
  ${UiScale} ${UI_PAGE_W} $0
  ${UiScale} ${UI_PAGE_H} $1
  System::Call 'user32::SetWindowPos(p $UiPage, p 0, i 0, i 0, i r0, i r1, i 0x16)'
  ; Paints everything at once, so that nothing flickers while the numbers run.
  System::Call 'user32::GetWindowLongW(p $UiPage, i -20) i .r0'
  IntOp $0 $0 | 0x02000000 ; WS_EX_COMPOSITED
  System::Call 'user32::SetWindowLongW(p $UiPage, i -20, i r0)'
  ShowWindow $mui.InstFilesPage.ProgressBar ${SW_HIDE}
  ShowWindow $mui.InstFilesPage.ShowLogButton ${SW_HIDE}
  ShowWindow $mui.InstFilesPage.Log ${SW_HIDE}

  ${If} $UpdateMode = 1
    StrCpy $R3 3
    StrCpy $R8 "$(uiUpdating)"
  ${Else}
    StrCpy $R3 1
    StrCpy $R8 "$(uiInstalling)"
  ${EndIf}
  Call UiFrameShow
  ${UiLabel} $UiTitle $UiPage "$R8" $UiFontTitle ${UI_INK_RGB} 0 0 ${UI_PAGE_W} 34
  ${UiLabel} $UiPercent $UiPage "0%" $UiFontPercent ${UI_INK_RGB} -3 92 ${UI_PAGE_W} 78

  ${UiCanvasBegin} ${UI_PAGE_W} 12 ${UI_PAPER}
  ${UiCanvasRound} 0 0 ${UI_PAGE_W} 12 12 ${UI_TRACK}
  Call UiCanvasEnd
  ${UiCreate} $UiTrack $UiPage "STATIC" ${UI_BITMAP_STYLE} "" 0 184 ${UI_PAGE_W} 12
  SendMessage $UiTrack 0x172 0 $UiCanvasBitmap
  ${UiCanvasBegin} ${UI_PAGE_W} 12 ${UI_PAPER}
  ${UiCanvasRound} 0 0 ${UI_PAGE_W} 12 12 "feather"
  Call UiCanvasEnd
  ${UiCreate} $UiFill $UiPage "STATIC" ${UI_BITMAP_STYLE} "" 0 184 ${UI_PAGE_W} 12
  SendMessage $UiFill 0x172 0 $UiCanvasBitmap
  ; Only the part that is done shows.
  System::Call 'gdi32::CreateRectRgn(i 0, i 0, i 0, i 0) p .r0'
  System::Call 'user32::SetWindowRgn(p $UiFill, p r0, i 0)'
  System::Call 'user32::SetWindowPos(p $UiFill, p 0, i 0, i 0, i 0, i 0, i 0x13)' ; HWND_TOP
  StrCpy $UiProgress 0

  ; The text of the standard page, which also has the messages of errors. It may need two lines.
  System::Call 'user32::SetWindowLongW(p $mui.InstFilesPage.Text, i -16, i ${UI_LABEL_STYLE})'
  ${UiScale} 214 $0
  ${UiScale} ${UI_PAGE_W} $1
  ${UiScale} 66 $2
  System::Call 'user32::SetWindowPos(p $mui.InstFilesPage.Text, p 0, i 0, i r0, i r1, i r2, i 0x14)'
  SendMessage $mui.InstFilesPage.Text ${WM_SETFONT} $UiFontText 0
  SetCtlColors $mui.InstFilesPage.Text "${UI_MUTED_RGB}" "${UI_PAPER_RGB}"
FunctionEnd

; Moves the bar to `percent`. Sections run in a thread of their own, so the window stays alive. NSIS
; does not say how far it is within a file, so this only knows which steps are done.
!macro UiProgress percent
  Push ${percent}
  Call UiProgress
!macroend
!define UiProgress "!insertmacro UiProgress"

Function UiProgress
  Exch $0
  ${If} ${Silent}
    Pop $0
    Return
  ${EndIf}
  Push $1
  Push $2
  ${DoWhile} $UiProgress < $0
    IntOp $UiProgress $UiProgress + 2
    ${If} $UiProgress > $0
      StrCpy $UiProgress $0
    ${EndIf}
    ${NSD_SetText} $UiPercent "$UiProgress%"
    IntOp $1 $UiProgress * ${UI_PAGE_W}
    IntOp $1 $1 * $UiDpi
    IntOp $1 $1 / 9600
    ${UiScale} 12 $2
    System::Call 'gdi32::CreateRectRgn(i 0, i 0, i r1, i r2) p .r1'
    System::Call 'user32::SetWindowRgn(p $UiFill, p r1, i 1)'
    Sleep 10
  ${Loop}
  Pop $2
  Pop $1
  Pop $0
FunctionEnd

; What the standard text says from now on, instead of the name of each file
!macro UiStatus text
  SetDetailsPrint both
  DetailPrint "${text}"
  SetDetailsPrint listonly
!macroend
!define UiStatus "!insertmacro UiStatus"

; NSIS also calls this as soon as the installation has failed, and stays on the page.
Function UiProgressPageLeave
  ${If} ${Abort}
    Call UiShowFailure
  ${ElseIf} $PassiveMode <> 1
    StrCpy $R3 2
    Call UiNextSheet
  ${EndIf}
FunctionEnd

; The reason is in the text of the standard page. Of its buttons, only this one is enabled then.
Function UiShowFailure
  ${NSD_SetText} $UiTitle "$(uiFailed)"
  ShowWindow $UiPercent ${SW_HIDE}
  ShowWindow $UiFill ${SW_HIDE}
  ShowWindow $UiTrack ${SW_HIDE}
  ${UiScale} 52 $0
  ${UiScale} ${UI_PAGE_W} $1
  ${UiScale} 180 $2
  System::Call 'user32::SetWindowPos(p $mui.InstFilesPage.Text, p 0, i 0, i r0, i r1, i r2, i 0x14)'
  ; NSIS has asked what to do about a file that cannot be written, but leaves the last status there.
  ${NSD_GetText} $mui.InstFilesPage.Text $0
  ${If} $0 == "$(uiPreparing)"
  ${OrIf} $0 == "$(uiCopying)"
  ${OrIf} $0 == "$(uiOpensAfter)"
    ${NSD_SetText} $mui.InstFilesPage.Text "$(uiCannotCopy)"
  ${EndIf}

  StrCpy $UiPillText "$(uiClose)"
  StrCpy $UiPillQuiet 0
  Call UiPillDraw
  IntOp $R1 ${UI_PAGE_W} - $UiPillWidth
  ${UiCreate} $R2 $UiPage "STATIC" ${UI_BITMAP_STYLE} "" $R1 252 $UiPillWidth 40
  SendMessage $R2 0x172 0 $UiPillBitmap
  System::Call 'user32::SetWindowLongW(p $mui.Button.Cancel, i -16, i ${UI_BUTTON_STYLE})'
  IntOp $R1 $R1 + ${UI_PAGE_X}
  ${UiScale} $R1 $0
  IntOp $1 252 + ${UI_PAGE_Y}
  ${UiScale} $1 $1
  ${UiScale} $UiPillWidth $2
  ${UiScale} 40 $3
  System::Call 'user32::SetWindowPos(p $mui.Button.Cancel, p 0, i r0, i r1, i r2, i r3, i 0x40)' ; on top, shown
  !insertmacro UiPillButton $mui.Button.Cancel
  ${NSD_SetFocus} $mui.Button.Cancel
FunctionEnd

; ---- Third page: done

Function UiDonePage
  ${If} $PassiveMode = 1
    Abort
  ${EndIf}
  StrCpy $UiFinished 1
  StrCpy $UiOpen 0
  StrCpy $R3 2
  Call UiFrameShow
  Call UiPageCreate
  ${UiLabel} $UiTitle $UiPage "$(uiInstalled)" $UiFontTitle ${UI_INK_RGB} 0 0 ${UI_PAGE_W} 34
  ${UiCanvasBegin} 176 152 ${UI_PAPER}
  ${UiCanvasPicture} icon.png 12 0 152 152
  Call UiCanvasEnd
  ${UiCreate} $0 $UiPage "STATIC" ${UI_BITMAP_STYLE} "" 100 66 176 152
  SendMessage $0 0x172 0 $UiCanvasBitmap

  ${UiPill} $UiOpenButton $UiPage "$(uiOpen)" 0 ${UI_PAGE_W} 252 UiOpenApplication
  IntOp $R9 ${UI_PAGE_W} - $UiPillWidth
  IntOp $R9 $R9 - 10
  ${UiPill} $0 $UiPage "$(uiClose)" 1 $R9 252 UiNext
  ; NSIS has disabled both while it was installing. The second is for the button in the title bar.
  EnableWindow $mui.Button.Next 1
  EnableWindow $mui.Button.Cancel 1
  System::Call 'user32::GetSystemMenu(p $HWNDPARENT, i 0) p .r0'
  System::Call 'user32::EnableMenuItem(p r0, i 0xF060, i 0)' ; SC_CLOSE, MF_ENABLED
  ${NSD_SetFocus} $UiOpenButton
  nsDialogs::Show
FunctionEnd

Function UiOpenApplication
  StrCpy $UiOpen 1
  Call UiNext
FunctionEnd

Function UiDonePageLeave
  ${If} $UiOpen = 1
    Call RunMainBinary
  ${EndIf}
FunctionEnd

; Closing the window on the last page is the same as the button there.
Function UiUserAbort
  ${If} $UiFinished = 1
    System::Call 'user32::PostMessageW(p $HWNDPARENT, i ${WM_COMMAND}, p 1, p 0)'
    Abort
  ${EndIf}
FunctionEnd

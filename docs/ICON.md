# Rusty Plumber 아이콘

2026-12-14에 내장 이미지 생성 도구로 만든 [투명 PNG](../assets/rusty-plumber.png)를 Qt 리소스로 사용한다. [Windows ICO](../assets/rusty-plumber.ico)는 같은 원본을 256·128·64·48·32·24·16픽셀로 패키징한 파일이다. 열려 있는 터미널이나 실제 파일 내용은 사용하지 않았다.

## 최종 프롬프트

Design one polished original square desktop app icon on a truly transparent background. On the left a short chunky bright green cylindrical arcade-style pipe lies horizontally with its thick flared circular open rim facing RIGHT. Out of its right-facing mouth, a black terminal window sticks halfway out horizontally to the RIGHT. The front green lip occludes the left edge of the terminal, making the window look inserted halfway in the pipe. The exposed right half is a nearly square black screen facing the viewer with slightly rounded corners, a slim charcoal title bar, and a large bold white >_ prompt. Crisp simplified vector-like cel shading, bold dark outlines, bright mint highlight, emerald shadows. A compact silhouette centered and filling the square with narrow transparent margins. Readable even as a tiny taskbar icon. No background tile, no ground, no shadow outside the object, no characters, no words, no other objects, no watermark.

## Windows 아이콘 갱신

ImageMagick 7을 설치한 환경에서 프로젝트 루트 기준으로 실행한다. Arch 계열에서는 `sudo pacman -S --needed imagemagick`으로 설치할 수 있다. 일반 빌드에는 필요 없다.

```sh
magick assets/rusty-plumber.png -define icon:auto-resize=256,128,64,48,32,24,16 assets/rusty-plumber.ico
```

## 2026-12-14 수정

내장 이미지 생성 도구로 원본을 두 차례 수정했다. 짙은 녹색 몸체와 끝단의 높이를 맞추고 검정 화면 왼쪽 위에 작은 흰색 프롬프트를 배치했다. 출력물을 투명 정사각형으로 패키징해 기존 1254×1254 PNG 크기를 유지했다. 흰색 영역의 경계는 389×236에서 155×93픽셀로 바뀌었다. 가로 320, 630픽셀 위치에서 불투명도 50% 기준으로 측정한 몸체와 끝단의 높이는 모두 668픽셀이다.

### 1차 수정 프롬프트

Edit this exact application icon, preserve the transparent square canvas, composition, horizontal pipe, black terminal and three colored dots. Three precise changes. (1) Make the straight cylindrical pipe body on the LEFT much thicker vertically so it is 98% of the outside height of the pipe rim. The top of the pipe body must be practically flush with the top of the rim, bottom practically flush with bottom. Only 1% inset on each edge. The body's outer black outline should run from y=258 to y=1042 if the rim runs from y=250 to y=1050. Keep a distinct rim using its existing curved seam and shading, NOT a raised collar. (2) Replace the bright neon green with a darker, moderately desaturated forest green, retaining clean lighter green highlights and deep shadow bands. (3) Scale the white >_ prompt down to 40% of its original width and height. Move it to the upper-left of the visible black terminal screen just below its title bar with a small padding. Keep the rest of the screen empty and black. Keep the same bold outlines. Transparent background, no additional elements.

### 최종 수정 프롬프트

Edit this icon. The pipe barrel at the LEFT is still far too thin. Increase ONLY the HEIGHT of the left barrel by a factor of 1.33, growing BOTH upwards and downwards, so it is the SAME HEIGHT as the entire circular green lip. Viewed as a silhouette the pipe should now have a FLAT STRAIGHT horizontal top outline from the far left, seamlessly flush all the way across the top of the rim, and a flat continuous horizontal bottom outline too. No bump, no raised collar! Keep the black curved seam separating the barrel and ring. Double the size of the existing white >_ glyph group, keeping it at the upper left corner of the screen. Preserve dark forest green color, thick black outline, simple highlights, terminal, other details and transparent background.

## 2026-12-15 보조선 기준 수정

사용자가 표시한 1254×1254 PNG를 기준으로 내장 이미지 생성 도구로 몸체를 수정하고 Qt로 합성했다. 첨부본의 둥근 머리와 터미널을 유지하고 검은 보조선은 제거했다. 불투명도 50% 기준으로 x=250에서 몸체는 y=286~1021(736픽셀), x=625에서 머리는 y=249~1049(801픽셀)이다.

흰색 `>_`의 왼쪽 위 좌표는 (658, 529)에서 (661, 529)로 이동했다. 이동 전후의 100×68픽셀 영역을 같은 위치에 맞춰 비교한 결과 다른 픽셀은 0개였다. 위 변환 명령으로 Windows용 ICO의 7개 크기를 갱신했다.

### 내장 이미지 편집 프롬프트

Edit this uploaded, transparent 1254x1254 Rusty Plumber application icon. The thin black hand-drawn lines in the transparent area just ABOVE and BELOW the green pipe barrel on the LEFT are guides — fill that area by making that barrel thicker to the guide lines. New outer top horizontal contour of the barrel must be y=286 (22.8% down the whole square) from x=142 to x=515. New outer bottom horizontal contour at y=1021 (81.4% down the square) from x=125 to x=518. Round the far left end smoothly into these new edges keeping the original leftmost x=23. The body should measure 735 px tall, about 92% of the rounded lip's height, leaving a small 35 pixel step above and below. Do not leave any thin construction lines. Keep the forest-green bands, same black outlines and highlights. Keep the large rounded circular head EXACTLY as in the input, unchanged in shape, height and position. Do NOT enlarge or recenter the whole icon. The black terminal is unchanged except the white >_ prompt must be translated exactly 3 pixels right with no change of scale or vertical position. Keep the tiny prompt in the upper left. Transparent exterior. No other changes.

## 2026-12-15 무광 레트로 배색

내장 이미지 편집 도구로 파이프 광택을 제거하고 편집 결과에서 녹색 세 톤(`#3E7F4C`, `#215D3F`, `#0F3C2A`)을 추출했다. Qt로 이전 윤곽에 세 색을 적용하고 몸체 위아래를 각각 10픽셀씩 줄였다. 검은 외곽선과 경계의 안티앨리어싱을 유지했다.

1254×1254 PNG의 불투명도 50% 기준으로 몸체(x=250)는 y=296~1011로 716픽셀, 머리(x=625)는 y=249~1049로 801픽셀이다. 프롬프트와 버튼을 포함한 터미널 영역(x=650, y=410, 560×480)은 직전 PNG와 픽셀 단위로 일치한다. 같은 PNG로 ICO의 7개 크기를 다시 만들었다.

### 내장 이미지 편집 프롬프트

Edit the provided transparent application icon, keeping exactly the original square framing, layout, size and black outline. Keep the entire terminal window, the three colored dots, the tiny white >_ and the large round pipe rim geometry fixed. Make the left pipe barrel very slightly less thick, moving its top edge down by 10 pixels and its bottom edge up by 10 pixels in this 1254 square. The large circular collar remains bigger, same height and width as before. Recolor the WHOLE pipe including the collar to a matte retro arcade cel-shaded design. Delete both pale shiny highlight patches completely. Use exactly three flat matte forest greens for the pipe: medium leaf green #38884A across the upper half, deep green #20623B in the middle and around the rim opening, and very dark pine green #103C29 in the bottom shadow. Broad horizontal solid color bands with crisp cuts, subtle curved planes at the rim. Black outlines. No white or mint shine on pipe, no reflection, no highlight stripes, no gradients, no texture, no glow, no noise or dithering, no drop shadow. Clean smooth contours with simple retro game colors. Keep transparent background.

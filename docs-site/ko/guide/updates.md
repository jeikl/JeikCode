# 업데이트 및 제거

데스크톱 앱, 다른 머신에서 연 브라우저, 헤드리스 CLI 모두 다중 버전 업데이트와 롤백을 지원합니다. Windows, macOS, Linux에서 동일한 명령을 사용하며, 안내 프롬프트는 JeikCode 인터페이스 언어(중국어 간체, 영어, 베트남어)를 따릅니다.

## 데스크톱 및 WebUI

오른쪽 상단의 업데이트 패널을 열고 **Stable** 또는 **Preview**를 선택한 뒤 릴리스 노트를 읽고 설치하세요. 데스크톱 앱은 두 가지 업데이트 모드를 추가로 제공합니다:

- **빠른 코어 핫 업데이트(Quick Core Hot-Update)**: 코어 서비스와 UI만 교체합니다.
- **전체 데스크톱 업데이트(Full Desktop Update)**: 전체 데스크톱 패키지를 다운로드하고 설치하여 셸과 코어를 모두 업데이트합니다.

업데이트가 완료되면 페이지가 새로고침됩니다. 같은 서비스에 연결된 스마트폰, 다른 컴퓨터 또는 다른 브라우저도 동일한 방식으로 업데이트 및 롤백됩니다.

### 다운로드 소스, 미러 저장 및 업데이트 중지

- **다운로드 소스 선택 및 지연 측정**: 업데이트 창에서 **글로벌**과 **중국 본토**를 직접 전환하고, 기본 내장 미러(`https://v4.gh-proxy.org` 우선, `https://gh-proxy.org`, `https://v6.gh-proxy.org`, `https://g.blfrp.cn`) 및 사용자 지정 미러의 응답 속도를 측정하여 저장합니다.
- **버전 조회와 다운로드 분리**: 버전 확인 및 릴리스 노트는 계속 `https://jeikcode.top/api/releases`에서 가져오며, 매니페스트와 패키지 다운로드만 선택한 미러를 우선 사용하고 실패 시 GitHub로 자동 폴백합니다.
- **업데이트 중지**: 다운로드가 지연되거나 0%에서 멈춘 경우 **업데이트 중지** 버튼을 클릭하면 즉시 전송을 중단하고 불완전한 임시 파일을 정리한 뒤 소스 선택을 복원합니다.
- **미러 설치 시 자동 구성 저장**: `-Mirror`, `--mirror` 또는 `JEIKCODE_MIRROR`로 설치하면 `~/.jeikcode/config.toml` 상단에 `update_region`, `update_mirror`, `update_custom_mirrors`가 자동으로 기록되어 WebUI, 데스크톱, TUI(`/update`), CLI(`up`, `down`, `update`)가 동일 설정을 공유합니다.

## 명령줄

헤드리스 서버에서는 다음 명령을 실행하세요. 데스크톱 창이 필요하지 않습니다. 프롬프트 없이 설정 변경을 적용하려면 `-y`를 추가하세요.

### 게시된 버전 목록 조회

```bash
jeikcode list
jeikcode list main
jeikcode list beta
```

`list`와 `list main`은 안정(stable) 릴리스를 표시합니다. `list beta`는 프리뷰(preview) 릴리스를 표시합니다. 가장 최신 항목에는 `latest`가, 현재 실행 중인 버전에는 `current`가 표시됩니다.

### 최신 버전으로 이동

```bash
jeikcode up
jeikcode up main
jeikcode up main vX.Y.Z
jeikcode up beta
jeikcode up beta vX.Y.Z-beta.N
jeikcode upgrade --beta -y
```

`up`, `update`, `upgrade`는 모두 같은 명령입니다. 채널을 지정하지 않으면 최신 안정 릴리스를 설치합니다. `up main`은 최신 안정 릴리스를 설치하며, 뒤에 버전을 붙이면 해당 안정 릴리스를 설치합니다. `up beta`는 최신 프리뷰를 설치하며, 뒤에 버전을 붙이면 해당 프리뷰를 설치합니다. `--main`과 `--beta` 옵션은 `upgrade` 뒤에서도 사용할 수 있습니다.

대상 버전이 실행 중인 버전보다 새롭지 않으면 명령이 `down`을 사용하도록 안내합니다.

### 특정 버전 또는 이전 버전 설치

```bash
jeikcode down main vX.Y.Z
jeikcode down beta vX.Y.Z-beta.N
```

`down`과 `downgrade`는 같은 명령입니다. 채널과 버전을 모두 지정해야 합니다.

### 디스크의 이전 바이너리로 복원

```bash
jeikcode rollback
```

실행 중인 프로그램을 디스크에 보관된 이전 백업으로 교체합니다. 다시 다운로드하지 않습니다. `jeikcode up rollback`도 동일하게 동작합니다.

## 제거

```bash
jeikcode uninstall
jeikcode uninstall simple
jeikcode uninstall all
```

- `jeikcode uninstall`은 제거 과정을 안내하며 사용자 설정을 유지할지 묻습니다. 프로그램과 PATH 항목은 항상 제거됩니다.
- `jeikcode uninstall simple`은 프로그램과 PATH 항목만 제거하고 사용자 설정은 유지합니다. 아무것도 묻지 않으므로 스크립트나 에이전트가 실행하기 좋습니다.
- `jeikcode uninstall all`은 프로그램, PATH 항목, 모든 사용자 설정을 제거합니다. 아무것도 묻지 않으므로 스크립트나 에이전트가 실행하기 좋습니다.

사용자 설정은 홈 디렉터리 아래 `.jeikcode`(Unix에서는 `~/.jeikcode`)에 저장됩니다. `JEIKCODE_HOME`이 설정되어 있으면 대신 해당 디렉터리를 사용합니다. `simple`과 `all`은 프로그램을 제거하기 전에 실행 중인 다른 JeikCode 프로세스를 중지합니다.

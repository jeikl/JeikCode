# WebUI 및 원격 접속

대화형 터미널 환경(TUI) 외에도 JeikCode는 통합 웹 기반 그래픽 사용자 인터페이스를 제공합니다. 브라우저에서 다중 턴 대화와 작업 공간 관리를 위한 시각적 캔버스를 제공할 뿐만 아니라 터미널과 동일한 실시간 세션 컨텍스트를 공유하여 로컬 네트워크와 공용 인터넷 전반에서 유연한 원격 접속을 지원합니다.

---

## WebUI 실행 방법

### 방법 1: 데스크톱 애플리케이션 (권장)

공식 데스크톱 애플리케이션(Windows / macOS / Linux)을 설치하고 바로 실행하세요:

- **즉각적인 네이티브 GUI**: 아이콘을 더블 클릭하면 전체 채팅과 작업 공간 기능을 갖춘 네이티브 창이 열립니다.
- **자동 네트워크 전체 바인딩 및 토큰**: 데스크톱 백그라운드 서버는 기본적으로 `0.0.0.0`에 바인딩되며 암호학적으로 안전한 무작위 액세스 토큰을 생성합니다.
- **원활한 로컬 및 다중 기기 협업**: 로컬 창은 토큰이 자동 주입된 상태로 열립니다. 동일한 로컬 네트워크에 있는 다른 기기(스마트폰, 태블릿, 노트북)에서도 브라우저로 `http://<your-ip>:13457/?token=<random-token>`에 접속해 원활하게 협업할 수 있습니다.

---

### 방법 2: 대화형 터미널에서 원클릭 실행

활성화된 JeikCode 터미널 세션에서 슬래시 명령을 입력하세요:

```text
/webui
```

이 명령은 자동으로 다음 작업을 수행합니다:
1. 로컬 머신에서 경량 HTTP / WebSocket 서버 시작 (기본값: `127.0.0.1:13457`)
2. 기본 웹 브라우저로 `http://127.0.0.1:13457/?token=<security-token>` 열기
3. 활성 터미널 세션을 브라우저 인터페이스와 실시간으로 동기화

WebUI 서비스를 중지하려면 터미널에 다음을 입력하세요:

```text
/webui stop
```

---

### 방법 3: CLI 명령으로 직접 실행

헤드리스 서버 환경이거나 터미널 TUI를 건너뛰고 싶다면 명령줄에서 인수를 직접 전달하세요:

```bash
# 인증 토큰과 함께 모든 인터페이스에서 수신 대기 (보안: 외부 노출 시 토큰 필수)
jeikcode --host 0.0.0.0 --port 13457 --token your-secret-token

# 또는 동일한 serve / daemon 하위 명령 사용
jeikcode serve --host 0.0.0.0 --port 13457 --token your-secret-token

# 토큰 없는 모드 (완전히 신뢰할 수 있고 격리된 사설 네트워크에서만 허용)
jeikcode --host 0.0.0.0 --port 13457 --no-token
```

> 🔒 **보안 요구사항**: 비루프백 주소(`127.0.0.1` 또는 `localhost` 이외의 주소)에 바인딩할 때 **서버는 `--token` 또는 `JEIKCODE_SERVER_TOKEN` 환경 변수를 통한 액세스 토큰을 엄격하게 강제합니다**. 외부 인터페이스에서 토큰 없이 시작하면 무단 명령 실행이나 파일 시스템 변조를 방지하기 위해 fail-closed로 종료됩니다.

---

## 안전한 원격 및 모바일 접속 가이드

::: danger 보안 우선: 외부 공개 시 필수 인증
JeikCode는 임의의 셸 명령을 실행하고 로컬 코드 파일을 편집할 수 있는 권한을 가집니다. **외부 공개에는 반드시 액세스 토큰이 필요하며, 인증되지 않은 공개 포트는 엄격히 거부됩니다.**
:::

### 옵션 1: 프라이빗 오버레이 네트워크 (EasyTier / Tailscale / WireGuard / P2P VPN)
1. 개발 머신과 모바일 기기/노트북에 EasyTier, Tailscale 또는 WireGuard를 설치합니다.
2. 서버를 VPN 주소에 바인딩합니다:
   ```bash
   jeikcode --host <VPN-IP> --port 13457 --token your-token
   ```
3. 외부 공개 위험 없이 암호화된 VPN IP를 사용해 모바일 브라우저에서 연결합니다.

### 옵션 2: SSH 포트 포워딩 터널 (SSH Tunnel)
원격 클라우드 서버에서 개발할 때:

```bash
# 로컬 워크스테이션에서 포트 포워딩 실행
ssh -N -L 13457:127.0.0.1:13457 user@your-remote-server
```

로컬 브라우저에서 `http://127.0.0.1:13457/?token=...`을 열어 원격 세션에 안전하게 접속하세요.

### 옵션 3: Nginx 리버스 프록시 + HTTPS + HTTP 기본 인증
사용자 지정 도메인으로 공유 액세스를 제공할 때는 SSL 암호화와 비밀번호 인증을 강제하세요:

```nginx
location / {
    # HTTP 기본 인증 강제
    auth_basic "JeikCode Workspace";
    auth_basic_user_file /etc/nginx/.htpasswd;

    # 로컬 데몬으로 프록시
    proxy_pass http://127.0.0.1:13457;
    proxy_http_version 1.1;

    # 실시간 동기화를 위한 필수 WebSocket 헤더
    proxy_set_header Upgrade $http_upgrade;
    proxy_set_header Connection "upgrade";
    proxy_set_header Host $host;
    proxy_set_header X-Real-IP $remote_addr;
}
```

### 옵션 4: 공인 IPv6 + DDNS + 토큰 접속 (초고속 및 권장)
표준 `--host 0.0.0.0`으로 실행하면 JeikCode는 별도의 복잡한 설정 없이 기본적으로 IPv4와 IPv6(`[::]`) 듀얼 스택 수신 대기를 자동으로 시도합니다. 대부분의 가정용 광대역 및 모바일 네트워크는 이제 기본 공인 IPv6 주소를 제공합니다:
1. **서버 시작 (기본 듀얼 스택)**:
   ```bash
   # --host 0.0.0.0은 보안 토큰과 함께 듀얼 스택(IPv4 + IPv6) 수신 대기를 자동으로 시도합니다
   jeikcode --host 0.0.0.0 --port 13457 --token your-secret-token
   ```
2. **동적 DNS (DDNS) 연동**: 도메인을 소유하고 있다면 DDNS 도구(예: DDNS-Go, Cloudflare DDNS 또는 클라우드 제공자 DNS)를 사용해 호스트의 동적 IPv6를 하위 도메인(예: `jeik.yourdomain.com`)에 자동으로 매핑하세요.
3. **초고속 직접 접속**: 서드파티 VPN 오버헤드 없이 비밀 토큰으로 보호되는 `http://jeik.yourdomain.com:13457/?token=your-secret-token` (또는 `http://[your-ipv6-address]:13457/?token=...`)를 통해 스마트폰이나 원격 노트북에서 직접 접속하세요.

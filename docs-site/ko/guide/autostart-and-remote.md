# 자동 실행 및 원격 접속

JeikCode는 물리 머신, 클라우드 서버, NAS 또는 라우터에서 상시 실행되는 백그라운드 서비스로 동작할 수 있습니다. 데스크톱 앱이나 WebUI 원격 접속 패널에서 이를 관리할 수 있습니다.

## 데스크톱 자동 실행

데스크톱 앱에서 **시스템 설정(System Settings)**을 열고 **로그인 시 실행(Launch at login)**을 활성화하세요. Windows는 로그인 후 트레이에서 JeikCode를 백그라운드로 자동 시작하며, macOS는 `launchd` Launch Agent를 사용합니다.

## CLI 백그라운드 서비스

대화형 터미널에서 서버를 시작하면 JeikCode가 네이티브 서비스 등록 여부를 묻습니다:

```bash
jeikcode --host 0.0.0.0 --port 13457 --token your-secure-token
# 동일한 명령:
jeikcode serve --host 0.0.0.0 --port 13457 --token your-secure-token

# 설치된 JeikCode 백그라운드 서비스 목록 조회
jeikcode server list

# 서비스 중지 및 제거
jeikcode server uninstall <SERVICE_ID>
```

확인 후 JeikCode는 플랫폼 서비스를 자동으로 구성합니다:

- **Linux**: `systemd` 유닛
- **OpenWrt / iStoreOS**: `procd` 서비스
- **macOS**: 사용자 수준 `launchd` Agent
- **Windows**: JeikCode를 백그라운드로 자동 시작하는 로그온 작업

비대화형 환경에서는 설정 마법사를 건너뛰고 서버를 포그라운드에서 유지합니다.

## WebUI 원격 접속

데스크톱 앱과 WebUI 모두 다음 항목을 설정할 수 있는 **원격 접속(Remote Access)** 패널을 제공합니다:

- 수신 대기 주소: `127.0.0.1` 또는 `0.0.0.0`
- 포트: 기본값 `13457`
- 액세스 토큰
- HTTP 또는 HTTPS
- HTTPS 인증서 모드: LAN 자체 서명(self-signed), 도메인 ACME 또는 사용자 지정 PEM

원격 접속이 활성화되면 패널에 복사 가능한 LAN 또는 공인 URL이 표시됩니다. 비루프백(non-loopback) 수신 대기 시 기본적으로 토큰이 필요하며, 인증을 명시적으로 비활성화한 경우에만 토큰 없는 접속이 허용됩니다.

const seconds = (ms) => Math.floor(ms / 1000);
const parts = (ms) => [Math.floor(seconds(ms) / 60), seconds(ms) % 60];

export const clock = (ms) => {
  const [minutes, rest] = parts(ms);
  return `${minutes}:${String(rest).padStart(2, "0")}`;
};

const ko = {
  passed: "통과",
  failed: "실패",
  left: "남음",
  unrun: "실행 안 함",
  live: "실시간",
  building: "빌드 중",
  ended: "끝남",
  cut: "끊김",
  toNow: "현재로",
  waiting: "테스트를 기다리는 중입니다.",
  buildingName: (name) => `빌드 중입니다. ${name}`,
  nothing: "실행된 테스트가 없습니다.",
  buildFailed: "빌드 실패",
  running: "실행 중",
  notRun: "아직 실행 안 함",
  allPassed: (count, ms) => `${count}개 통과, ${lastedKo(ms)}`,
  failedAt: (at, ms) => `${clock(at)}에 실패, ${lastedKo(ms)}`,
  passedIn: (ms) => lastedKo(ms),
  sides: (left, right) => [`왼쪽 ${left}`, `오른쪽 ${right}`],
  cutOff: (count) => `앞부분 ${count}줄 생략`,
  noCause: "까닭이 출력에 없습니다.",
  ask: "고쳐 달라고 하기",
  askTest: "이 테스트를 고쳐 줘.",
  askBuild: "이 빌드 오류를 고쳐 줘.",
  play: "재생",
  pause: "멈춤",
  close: "닫기",
  previous: "이전 실패",
  next: "다음 실패",
  moment: "실행 시각",
  results: "테스트 결과",
  scene: "테스트를 나타내는 점들. 방향키로 돌리고 더하기와 빼기로 확대합니다.",
  spoken: (passed, failed, left) => `통과 ${passed}개, 실패 ${failed}개, 남음 ${left}개`,
  spokenFailure: (name, cause) => `실패: ${name}. ${cause}`,
};

function lastedKo(ms) {
  if (ms < 1000) return `${Math.round(ms)}ms`;
  if (ms < 10_000) return `${(ms / 1000).toFixed(1)}초`;
  const [minutes, rest] = parts(ms);
  return minutes ? `${minutes}분 ${rest}초` : `${rest}초`;
}

const en = {
  passed: "Passed",
  failed: "Failed",
  left: "Left",
  unrun: "Not run",
  live: "Live",
  building: "Building",
  ended: "Finished",
  cut: "Cut off",
  toNow: "To now",
  waiting: "Waiting for the tests.",
  buildingName: (name) => `Building ${name}`,
  nothing: "No tests have run.",
  buildFailed: "Build failed",
  running: "Running",
  notRun: "Not run yet",
  allPassed: (count, ms) => `${count} passed in ${lastedEn(ms)}`,
  failedAt: (at, ms) => `Failed at ${clock(at)} after ${lastedEn(ms)}`,
  passedIn: (ms) => lastedEn(ms),
  sides: (left, right) => [`left ${left}`, `right ${right}`],
  cutOff: (count) => `${count} earlier lines left out`,
  noCause: "The output gives no reason.",
  ask: "Ask for a fix",
  askTest: "Please fix this test.",
  askBuild: "Please fix this build error.",
  play: "Play",
  pause: "Pause",
  close: "Close",
  previous: "Previous failure",
  next: "Next failure",
  moment: "Moment of the run",
  results: "Test result",
  scene: "Points that stand for tests. Arrow keys turn them, plus and minus zoom.",
  spoken: (passed, failed, left) => `${passed} passed, ${failed} failed, ${left} left`,
  spokenFailure: (name, cause) => `Failed: ${name}. ${cause}`,
};

function lastedEn(ms) {
  if (ms < 1000) return `${Math.round(ms)}ms`;
  if (ms < 10_000) return `${(ms / 1000).toFixed(1)}s`;
  const [minutes, rest] = parts(ms);
  return minutes ? `${minutes}m ${rest}s` : `${rest}s`;
}

export const wordsFor = (language) => (/^ko\b/i.test(language) ? ko : en);

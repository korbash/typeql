import { defineConfig } from '@playwright/test';
const origin='http://127.0.0.1:'+(process.env.TYPEQL_E2E_PORT || '4311');
export default defineConfig({
  expect: { timeout: 30000 },
  timeout: 60000,
  testDir: process.env.TYPEQL_TEST_DIR || './e2e', testMatch: '*.spec.ts', fullyParallel: false,
  use: { baseURL: origin, viewport: { width: 1440, height: 1000 }, launchOptions: { executablePath: process.env.CHROMIUM_PATH, args: ['--no-sandbox'] } },
  webServer: {
    command: 'node e2e/serve.ts',
    url: origin+'/api/health',
    timeout: 120000,
    reuseExistingServer: false,
    gracefulShutdown: {signal: 'SIGTERM', timeout: 20000},
  },
});

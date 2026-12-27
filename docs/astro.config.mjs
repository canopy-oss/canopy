import { defineConfig } from 'astro/config';
import starlight from '@astrojs/starlight';
import { createStarlightTypeDocPlugin } from 'starlight-typedoc';
import tailwindcss from '@tailwindcss/vite';

const [clientTypeDocPlugin, clientTypeDocSidebarGroup] = createStarlightTypeDocPlugin();
const [serverTypeDocPlugin, serverTypeDocSidebarGroup] = createStarlightTypeDocPlugin();
const [liveTypeDocPlugin, liveTypeDocSidebarGroup] = createStarlightTypeDocPlugin();

const sharedTypeDocConfig = {
  readme: 'none',
  skipErrorChecking: true,
  excludeProtected: false,
  useCodeBlocks: true,
  parametersFormat: 'table',
  interfacePropertiesFormat: 'table',
  typeAliasPropertiesFormat: 'table',
  enumMembersFormat: 'table',
  propertyMembersFormat: 'table',
  externalSymbolLinkMappings: {
    nsh: {
      '*': 'https://nsh.dev',
    },
    'nsh/base': {
      '*': 'https://nsh.dev',
    },
  },
};

const site = process.env.SITE_URL || 'https://canopy-oss.github.io';
const base = process.env.BASE_PATH || '/';
const repoUrl = process.env.REPO_URL || 'https://github.com/canopy-oss/canopy';

export default defineConfig({
  site,
  base,
  integrations: [
    starlight({
      title: 'Canopy',
      description:
        'An open-source, self-hosted collaborative workspace where everything is a plugin and humans work alongside AI agents.',
      logo: {
        light: './src/assets/canopy-mark-light.svg',
        dark: './src/assets/canopy-mark.svg',
        alt: 'Canopy',
      },
      favicon: '/favicon.svg',
      social: [
        { icon: 'github', label: 'GitHub', href: repoUrl },
      ],
      editLink: {
        baseUrl: `${repoUrl}/edit/main/docs/`,
      },
      customCss: ['./src/styles/starlight.css'],
      plugins: [
        clientTypeDocPlugin({
          entryPoints: ['../canopy-plugin/ts/client.ts'],
          tsconfig: './tsconfig.typedoc.json',
          output: 'docs/plugin-development/sdk-api/client',
          sidebar: {
            label: '@canopy-oss/plugin-sdk/client',
            collapsed: true,
          },
          typeDoc: {
            ...sharedTypeDocConfig,
            name: '@canopy-oss/plugin-sdk/client',
          },
        }),
        serverTypeDocPlugin({
          entryPoints: ['../canopy-plugin/ts/server.ts'],
          tsconfig: './tsconfig.typedoc.json',
          output: 'docs/plugin-development/sdk-api/server',
          sidebar: {
            label: '@canopy-oss/plugin-sdk/server',
            collapsed: true,
          },
          typeDoc: {
            ...sharedTypeDocConfig,
            name: '@canopy-oss/plugin-sdk/server',
          },
        }),
        liveTypeDocPlugin({
          entryPoints: ['../canopy-plugin/ts/live.ts'],
          tsconfig: './tsconfig.typedoc.json',
          output: 'docs/plugin-development/sdk-api/live',
          sidebar: {
            label: '@canopy-oss/plugin-sdk/live',
            collapsed: true,
          },
          typeDoc: {
            ...sharedTypeDocConfig,
            name: '@canopy-oss/plugin-sdk/live',
          },
        }),
      ],
      head: [
        {
          tag: 'link',
          attrs: {
            rel: 'preconnect',
            href: 'https://fonts.googleapis.com',
          },
        },
        {
          tag: 'link',
          attrs: {
            rel: 'preconnect',
            href: 'https://fonts.gstatic.com',
            crossorigin: '',
          },
        },
        {
          tag: 'link',
          attrs: {
            rel: 'stylesheet',
            href: 'https://fonts.googleapis.com/css2?family=Instrument+Serif:ital@0;1&family=Inter:wght@400;500;600;700&family=JetBrains+Mono:wght@400;500&display=swap',
          },
        },
      ],
      sidebar: [
        {
          label: 'Getting Started',
          items: [
            { label: 'Overview', slug: 'docs/getting-started/overview' },
            { label: 'Quickstart', slug: 'docs/getting-started/quickstart' },
            { label: 'Local Development', slug: 'docs/getting-started/local-development' },
            { label: 'Clients & Platforms', slug: 'docs/getting-started/clients' },
          ],
        },
        {
          label: 'Features',
          items: [
            { label: "Everything's a Plugin", slug: 'docs/features/plugins-architecture' },
            { label: 'Real-Time & Live CRDTs', slug: 'docs/features/realtime-crdts' },
            { label: 'AI Agents & ACP', slug: 'docs/features/ai-agents-acp' },
            { label: 'MCP Server', slug: 'docs/features/mcp-server' },
            { label: 'Automation & Webhooks', slug: 'docs/features/automation-webhooks' },
            { label: 'Starter Plugins', slug: 'docs/features/starter-plugins' },
          ],
        },
        {
          label: 'Configuration & Deployment',
          items: [
            { label: 'Server Configuration', slug: 'docs/configuration/server-config' },
            { label: 'Storage & Scaling', slug: 'docs/configuration/storage-scaling' },
            { label: 'Homebrew & Local', slug: 'docs/deployment/homebrew' },
            { label: 'Docker', slug: 'docs/deployment/docker' },
            { label: 'Kubernetes (Helm)', slug: 'docs/deployment/kubernetes-helm' },
          ],
        },
        {
          label: 'Tenant Administration',
          items: [
            { label: 'Tenants & Authentication', slug: 'docs/administration/tenants-auth' },
            { label: 'Managing Plugins', slug: 'docs/administration/managing-plugins' },
            { label: 'Agents & Service Accounts', slug: 'docs/administration/agents-service-accounts' },
          ],
        },
        {
          label: 'Plugin Development',
          items: [
            { label: 'Plugin Architecture', slug: 'docs/plugin-development/architecture' },
            { label: 'Build Your First Plugin', slug: 'docs/plugin-development/tutorial' },
            { label: 'Local Dev Workbench', slug: 'docs/plugin-development/workbench' },
            { label: 'Server SDK Guide', slug: 'docs/plugin-development/server-sdk' },
            { label: 'Frontend SDK & NSH UI', slug: 'docs/plugin-development/frontend-sdk' },
            { label: 'Sandbox & Packaging', slug: 'docs/plugin-development/sandbox-packaging' },
            {
              label: 'SDK API Reference',
              collapsed: true,
              items: [
                clientTypeDocSidebarGroup,
                serverTypeDocSidebarGroup,
                liveTypeDocSidebarGroup,
              ],
            },
          ],
        },
        {
          label: 'Reference',
          items: [
            { label: 'CLI Reference', slug: 'docs/reference/cli' },
            { label: 'REST & OpenAPI', slug: 'docs/reference/api' },
          ],
        },
      ],
    }),
  ],
  vite: {
    plugins: [tailwindcss()],
  },
});

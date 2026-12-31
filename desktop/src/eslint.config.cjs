// @ts-check
const eslint = require("@eslint/js");
const tseslint = require("typescript-eslint");
const angular = require("angular-eslint");
const jsdoc = require("eslint-plugin-jsdoc");
const eslintPluginPrettierRecommended = require("eslint-plugin-prettier/recommended");

module.exports = tseslint.config(
  { ignores: ["dist/", "node_modules/", ".angular/", "src/app/services/tauri-commands.generated.ts"] },

  {
    files: ["**/*.ts"],
    extends: [
      eslint.configs.recommended,
      ...tseslint.configs.recommended,
      ...angular.configs.tsRecommended,
      jsdoc.configs["flat/recommended-typescript"],
      eslintPluginPrettierRecommended,
    ],
    processor: angular.processInlineTemplates,
    rules: {
      "@angular-eslint/directive-selector": ["error", { type: "attribute", prefix: "app", style: "camelCase" }],
      "@angular-eslint/component-selector": ["error", { type: "element", prefix: "app", style: "kebab-case" }],
      "@angular-eslint/prefer-standalone": "error",
      "@angular-eslint/prefer-on-push-component-change-detection": "error",
      "@typescript-eslint/no-explicit-any": "error",
      "@typescript-eslint/no-unused-vars": ["error", { argsIgnorePattern: "^_" }],
      "no-empty": ["error", { allowEmptyCatch: true }],

      "no-console": "error",

      "jsdoc/require-jsdoc": [
        "error",
        {
          publicOnly: true,
          require: {
            FunctionDeclaration: true,
            MethodDefinition: true,
            ClassDeclaration: true,
            ArrowFunctionExpression: false,
            FunctionExpression: false,
          },
          contexts: [
            "ExportNamedDeclaration > FunctionDeclaration",
            "ExportNamedDeclaration > VariableDeclaration > VariableDeclarator > ArrowFunctionExpression",
            "TSInterfaceDeclaration",
            "TSTypeAliasDeclaration",
          ],
        },
      ],
      "jsdoc/require-description": ["error", { contexts: ["any"] }],
      "jsdoc/require-param-description": "error",
      "jsdoc/require-returns-description": "error",
      "jsdoc/check-param-names": "error",
      "jsdoc/check-tag-names": ["error", { definedTags: ["interface", "property", "future"] }],
      "jsdoc/check-types": "off",
      "jsdoc/require-param-type": "off",
      "jsdoc/require-returns-type": "off",
      "jsdoc/require-property-description": "error",
      "jsdoc/no-types": "off",
      "jsdoc/no-defaults": "off",
      "jsdoc/require-returns": "off",
      "jsdoc/require-param": "error",
    },
  },

  {
    files: ["**/*.ts"],
    ignores: ["**/*.spec.ts", "src/app/testing/**"],
    rules: {
      "no-restricted-syntax": [
        "error",
        {
          selector:
            "CallExpression[callee.property.name='invoke']:matches([callee.object.name='tauri'], [callee.object.property.name='tauri'])",
          message: "Call the generated function from services/tauri-commands.generated.ts instead of TauriService.invoke.",
        },
      ],
    },
  },

  {
    files: ["**/*.ts"],
    ignores: [
      "**/*.spec.ts",
      "src/app/testing/**",
      "src/app/settings/**",
      "src/app/services/pending-changes.service.ts",
    ],
    rules: {
      "no-restricted-imports": [
        "error",
        {
          patterns: [
            {
              group: ["**/tauri-commands.generated"],
              importNames: ["getDefaultLlmPair", "setDefaultLlmPair", "getPendingChanges"],
              message:
                "A chat tab has its own pair (services/tab-pair.ts); only the settings read the default pair and the pending changes.",
            },
          ],
        },
      ],
    },
  },

  {
    files: ["**/error-handler.ts"],
    rules: { "no-console": "off" },
  },

  {
    files: ["**/*.spec.ts"],
    rules: { "no-console": "off" },
  },

  {
    files: ["**/*.html"],
    extends: [
      ...angular.configs.templateRecommended,
      ...angular.configs.templateAccessibility,
    ],
    rules: {
      "@angular-eslint/template/prefer-control-flow": "error",
      "@angular-eslint/template/prefer-self-closing-tags": "error",
      "@angular-eslint/template/no-negated-async": "error",
      "@angular-eslint/template/banana-in-box": "error",
    },
  }
);

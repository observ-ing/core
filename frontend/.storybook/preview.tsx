import type { Preview } from "@storybook/react-vite";
import { withThemeFromJSXProvider } from "@storybook/addon-themes";
import { ThemeProvider, CssBaseline } from "@mui/material";
import { createMemoryRouter, RouterProvider } from "react-router-dom";
import { Provider } from "react-redux";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { initialize, mswLoader } from "msw-storybook-addon";
import { useGlobals } from "storybook/preview-api";
import { darkTheme, lightTheme } from "../src/theme";
import { makeMockStore } from "./mockStore";
import { defaultHandlers } from "./handlers";
import { TaxonNameOrderContext } from "../src/lib/taxonNames";

initialize({
  onUnhandledRequest: "bypass",
});

const preview: Preview = {
  // Which of a taxon's names leads (the app's Settings > Taxon names), so any
  // story can be checked both ways.
  globalTypes: {
    nameOrder: {
      description: "Taxon name order",
      toolbar: {
        title: "Name order",
        icon: "transfer",
        items: [
          { value: "common", title: "Common name first" },
          { value: "scientific", title: "Scientific name first" },
        ],
        dynamicTitle: true,
      },
    },
  },
  initialGlobals: { nameOrder: "common" },
  parameters: {
    controls: {
      matchers: {
        color: /(background|color)$/i,
        date: /Date$/i,
      },
    },
    a11y: {
      test: "todo",
    },
    msw: {
      handlers: defaultHandlers,
    },
  },
  loaders: [mswLoader],
  decorators: [
    (Story) => {
      const [{ nameOrder }, updateGlobals] = useGlobals();
      return (
        <TaxonNameOrderContext.Provider
          value={{
            scientificNameFirst: nameOrder === "scientific",
            setScientificNameFirst: (value) =>
              updateGlobals({ nameOrder: value ? "scientific" : "common" }),
          }}
        >
          <Story />
        </TaxonNameOrderContext.Provider>
      );
    },
    withThemeFromJSXProvider({
      themes: {
        light: lightTheme,
        dark: darkTheme,
      },
      defaultTheme: "dark",
      Provider: ThemeProvider,
      GlobalStyles: CssBaseline,
    }),
    (Story, context) => {
      const store = makeMockStore(context.parameters["storeOptions"]);
      // Fresh client per render so components using query hooks (likes,
      // comments, identifications) have a QueryClient and don't bleed cache
      // between stories.
      const queryClient = new QueryClient({
        defaultOptions: { queries: { retry: false }, mutations: { retry: false } },
      });
      const initialEntries = context.parameters["routerInitialEntries"] ?? ["/"];
      // A data router, like the app's, so components using `useBlocker` render.
      const router = createMemoryRouter([{ path: "*", element: <Story /> }], { initialEntries });
      return (
        <Provider store={store}>
          <QueryClientProvider client={queryClient}>
            <RouterProvider router={router} />
          </QueryClientProvider>
        </Provider>
      );
    },
  ],
};

export default preview;

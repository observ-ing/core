import { IMAGE_INPUT_ACCEPT } from "./imageSelection";

interface PickPhotosOptions {
  multiple?: boolean;
}

export function pickPhotos({ multiple }: PickPhotosOptions = {}): Promise<File[]> {
  return new Promise((resolve) => {
    const input = document.createElement("input");
    input.type = "file";
    input.accept = IMAGE_INPUT_ACCEPT;
    if (multiple) {
      input.multiple = true;
    }
    input.style.display = "none";
    input.addEventListener("change", () => {
      resolve(Array.from(input.files ?? []));
      input.remove();
    });
    input.addEventListener("cancel", () => {
      resolve([]);
      input.remove();
    });
    document.body.appendChild(input);
    input.click();
  });
}

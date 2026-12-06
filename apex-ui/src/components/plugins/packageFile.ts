export const PACKAGE_TYPE = '.apexplug';

/** The largest file the app reads as a package. */
const LARGEST = (16 << 20) + (64 << 10) + 120;

/** A chosen file: its bytes in base64, as the app takes them, or why it was not read. */
export type Chosen = { name: string; base64: string; error?: undefined } | { name: string; error: string };

export async function readPackage(file: File): Promise<Chosen> {
  if (file.size > LARGEST) return { name: file.name, error: 'The file is larger than a plugin package may be.' };
  try {
    const url = await new Promise<string>((resolve, reject) => {
      const reader = new FileReader();
      reader.onload = () => resolve(String(reader.result));
      reader.onerror = () => reject(reader.error);
      reader.readAsDataURL(file);
    });
    return { name: file.name, base64: url.slice(url.indexOf(',') + 1) };
  } catch {
    return { name: file.name, error: 'The file could not be read.' };
  }
}

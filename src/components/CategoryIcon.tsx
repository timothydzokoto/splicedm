import {
  Archive,
  File,
  FileText,
  Film,
  Image as ImageIcon,
  Music,
  Package,
} from "lucide-react";
import type { FileCategory } from "../types/download";

export const CATEGORY_LABELS: Record<FileCategory, string> = {
  video: "Video",
  audio: "Audio",
  programs: "Programs",
  compressed: "Compressed",
  documents: "Documents",
  images: "Images",
  other: "Other",
};

export const ALL_CATEGORIES: FileCategory[] = [
  "video",
  "audio",
  "programs",
  "compressed",
  "documents",
  "images",
  "other",
];

interface CategoryIconProps {
  category: FileCategory;
  size?: number;
}

export function CategoryIcon({ category, size = 16 }: CategoryIconProps) {
  switch (category) {
    case "video":
      return <Film size={size} />;
    case "audio":
      return <Music size={size} />;
    case "programs":
      return <Package size={size} />;
    case "compressed":
      return <Archive size={size} />;
    case "documents":
      return <FileText size={size} />;
    case "images":
      return <ImageIcon size={size} />;
    case "other":
      return <File size={size} />;
  }
}

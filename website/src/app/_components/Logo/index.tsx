import Image from "next/image";

type LogoProps = Omit<React.ComponentPropsWithoutRef<"div">, "children"> & {
  height?: number;
  width?: string | number;
  loading?: "eager" | "lazy";
  appearance?: "default" | "space";
  product?: "geod" | "agent";
};

export default function Logo({
  height = 36,
  width,
  loading = "eager",
  appearance = "default",
  product = "geod",
  style,
  ...rest
}: LogoProps) {
  const size = Math.max(1, Math.round(height));
  const label = product === "agent" ? "GeoD Agent" : "GeoD";
  return (
    <div
      {...rest}
      data-brand={product}
      style={{
        display: "inline-flex",
        flex: "none",
        alignItems: "center",
        gap: Math.round(size * 0.18),
        width,
        height: size,
        color: appearance === "space" ? "#f4f8ff" : "#111a30",
        whiteSpace: "nowrap",
        ...style,
      }}
    >
      <Image
        alt=""
        width={size}
        height={size}
        src={product === "agent" ? "/geod-site/g/agent.svg" : "/geod-site/g/geod.svg"}
        loading={loading}
        unoptimized
        style={{ flex: "none", objectFit: "contain" }}
      />
      <span style={{ fontSize: size * (product === "agent" ? 0.62 : 0.72), lineHeight: 1, fontWeight: 750, letterSpacing: "-0.04em" }}>
        {label}
      </span>
    </div>
  );
}

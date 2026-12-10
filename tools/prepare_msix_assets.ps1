param(
    [Parameter(Mandatory = $true)]
    [string] $SourceImage,
    [Parameter(Mandatory = $true)]
    [string] $OutputDirectory
)

$ErrorActionPreference = "Stop"
Add-Type -AssemblyName System.Drawing

if (-not (Test-Path -LiteralPath $SourceImage -PathType Leaf)) {
    throw "GitManager package icon was not found: $SourceImage"
}

New-Item -ItemType Directory -Force -Path $OutputDirectory | Out-Null
$source = [System.Drawing.Image]::FromFile((Resolve-Path -LiteralPath $SourceImage).Path)
try {
    foreach ($asset in @(
        @{ Name = "StoreLogo.png"; Width = 50; Height = 50 },
        @{ Name = "Square44x44Logo.png"; Width = 44; Height = 44 },
        @{ Name = "Square150x150Logo.png"; Width = 150; Height = 150 }
    )) {
        $bitmap = New-Object System.Drawing.Bitmap(
            $asset.Width,
            $asset.Height,
            [System.Drawing.Imaging.PixelFormat]::Format32bppArgb
        )
        try {
            $graphics = [System.Drawing.Graphics]::FromImage($bitmap)
            try {
                $graphics.Clear([System.Drawing.Color]::Transparent)
                $graphics.InterpolationMode = [System.Drawing.Drawing2D.InterpolationMode]::HighQualityBicubic
                $graphics.SmoothingMode = [System.Drawing.Drawing2D.SmoothingMode]::HighQuality
                $graphics.PixelOffsetMode = [System.Drawing.Drawing2D.PixelOffsetMode]::HighQuality
                $graphics.DrawImage($source, 0, 0, $asset.Width, $asset.Height)
            }
            finally {
                $graphics.Dispose()
            }
            $destination = Join-Path $OutputDirectory $asset.Name
            $bitmap.Save($destination, [System.Drawing.Imaging.ImageFormat]::Png)
        }
        finally {
            $bitmap.Dispose()
        }
    }
}
finally {
    $source.Dispose()
}

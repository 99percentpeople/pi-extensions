// The Windows SSH adapter accepts a fixed executable and -EncodedCommand.
// PowerShell bootstraps the verified exe only; no PI1 bytes pass through its
// text pipeline and no request, target path or machine string is interpolated.
export type WindowsShell = "pwsh" | "powershell";

function encoded(shell: WindowsShell, body: string) {
  const source = `$ErrorActionPreference='Stop'
try {
${body}
} catch { [Console]::Error.WriteLine($_.Exception.Message); exit 1 }`;
  return `${shell}.exe -NoLogo -NoProfile -NonInteractive -EncodedCommand ${Buffer.from(source, "utf16le").toString("base64")}`;
}

export function windowsArchitecture(shell: WindowsShell) {
  return encoded(shell, `[Console]::Write($(if ($env:PROCESSOR_ARCHITEW6432) { $env:PROCESSOR_ARCHITEW6432 } else { $env:PROCESSOR_ARCHITECTURE }))`);
}

export function windowsCache(shell: WindowsShell, hash: string, action: "probe" | "install" | "serve" | "once" | "overlay") {
  if (!/^[0-9a-f]{64}$/.test(hash)) throw new Error("Invalid desktop digest");
  const missing = action === "probe" ? "[Console]::Write('miss');exit 0" : "throw 'Missing native desktop cache'";
  // LocalAppData, the two cache directories and the executable must not be
  // redirectable or writable by another unprivileged identity. Do not repair
  // existing permissions or replace a corrupt executable during a probe.
  const setup = `$root=[Environment]::GetFolderPath('LocalApplicationData')
if (!$root -or ![IO.Path]::IsPathRooted($root)) { throw 'Missing local application data' }
$base=[IO.Path]::Combine($root,'pi-computer')
$dir=[IO.Path]::Combine($base,'${hash}')
$bin=[IO.Path]::Combine($dir,'pi-computer.exe')
$trusted=@([Security.Principal.WindowsIdentity]::GetCurrent().User.Value,'S-1-5-18','S-1-5-32-544')
function Check($p) {
  if ([IO.File]::GetAttributes($p) -band 1024) { throw 'Unsafe native desktop cache link' }
  $acl=Get-Acl -LiteralPath $p
  $sid=[Security.Principal.SecurityIdentifier]
  if ($acl.GetOwner($sid).Value -notin $trusted) { throw 'Unsafe native desktop cache owner' }
  $rules=$acl.GetAccessRules($true,$true,$sid)
  if (!$rules.Count) { throw 'Missing native desktop cache permissions' }
  foreach ($a in $rules) {
    if ($a.AccessControlType -eq 'Allow' -and !($a.PropagationFlags -band 2) -and ($a.FileSystemRights -band 0xd0156) -and $a.IdentityReference.Value -notin $trusted) { throw 'Unsafe native desktop cache permissions' }
  }
}
foreach ($p in $root,$base,$dir) {
  if (![IO.Directory]::Exists($p)) { ${action === "install" ? "[void][IO.Directory]::CreateDirectory($p)" : missing} }
  Check $p
}
function Verify($p) {
  Check $p
  $stream=[IO.File]::OpenRead($p)
  try {
    $sum=[Security.Cryptography.SHA256]::Create().ComputeHash($stream)
    if ([BitConverter]::ToString($sum).Replace('-','') -ne '${hash}') { throw 'Rust desktop helper checksum mismatch' }
  } catch { $stream.Dispose(); throw }
  return $stream
}
`;
  if (action === "install") return encoded(shell, setup + `$tmp=[IO.Path]::Combine($dir,[IO.Path]::GetRandomFileName())
$f=[IO.File]::Open($tmp,'CreateNew','Write','None')
try {
  try { [Console]::OpenStandardInput().CopyTo($f) } finally { $f.Dispose() }
  (Verify $tmp).Dispose()
  try { [IO.File]::Move($tmp,$bin) } catch [IO.IOException] { (Verify $bin).Dispose() }
} finally { [IO.File]::Delete($tmp) }`);
  const verify = `if (![IO.File]::Exists($bin)) { ${missing} }
$lock=Verify $bin
`;
  if (action === "probe") return encoded(shell, setup + verify + `$lock.Dispose();[Console]::Write('hit')`);
  // Inherit stdin (including EOF on disconnect). Redirect output as raw byte
  // streams: Windows PowerShell otherwise re-encodes PNGs and buffers frames.
  return encoded(shell, setup + verify + `$start=[Diagnostics.ProcessStartInfo]::new($bin,'${action}')
$start.UseShellExecute=$false
$start.WorkingDirectory=$dir
$start.RedirectStandardOutput=$true
$start.RedirectStandardError=$true
try { $child=[Diagnostics.Process]::Start($start) } finally { $lock.Dispose() }
$out=$child.StandardOutput.BaseStream.CopyToAsync([Console]::OpenStandardOutput())
$err=$child.StandardError.BaseStream.CopyToAsync([Console]::OpenStandardError())
$child.WaitForExit()
$out.Wait();$err.Wait();exit $child.ExitCode`);
}

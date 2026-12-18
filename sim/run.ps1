param([string]$what = 'dma', [string]$vivado = 'C:\AMDDesignTools\2025.2\Vivado')
# what = scan | dma.  Runs the RTL testbenches with Vivado's xsim (any simulator with SystemVerilog should work).
$ErrorActionPreference='Stop'
$S=Split-Path -Parent $MyInvocation.MyCommand.Path; $R=Join-Path $S '..\rtl'; $B=Join-Path $vivado 'bin'
$W="$S\work-$what"; New-Item -ItemType Directory -Force $W | Out-Null; Set-Location $W
Copy-Item "$R\fabric_engine.v","$R\mcpu_axil_mailbox.v","$R\mcpu_scan.v" $W
if ($what -eq 'scan') { $tb="$S\tb_scan.sv"; $top='tb_scan' } else { $tb="$S\tb_dma.sv"; $top='tb_dma' }
& "$B\xvlog.bat" --sv fabric_engine.v mcpu_axil_mailbox.v mcpu_scan.v $tb *> xvlog.out; if($LASTEXITCODE){Get-Content xvlog.out | Select-String 'ERROR'; throw "xvlog"}
& "$B\xelab.bat" --timescale 1ns/1ps $top -s sim *> xelab.out; if($LASTEXITCODE){Get-Content xelab.out | Select-String 'ERROR'; throw "xelab"}
& "$B\xsim.bat" sim -runall *> xsim.out
Select-String -Path xsim.out -Pattern 'ALL_|FAIL|MISMATCH|Fatal|FATAL|ERROR' | Select-Object -First 30 | ForEach-Object { $_.Line }

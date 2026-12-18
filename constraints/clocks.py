import json
clocks={}
def add(net,mhz,why):
 if net is None:return
 name=str(net.name)
 if name in clocks:
  if clocks[name]['mhz']!=mhz:raise RuntimeError('Conflicting clock '+name+' '+why)
 else:clocks[name]={'mhz':mhz,'reason':why};ctx.addClock(name,mhz)
for item in ctx.cells:
 name=str(item.first);c=item.second
 if str(c.type)=='GTXE2_CHANNEL':
  for p,f in [('CPLLLOCKDETCLK',50.0),('DRPCLK',125.0),('TXUSRCLK',125.0),('RXUSRCLK',125.0),('TXOUTCLK',100.0)]:add(c.ports[p].net,f,name+'.'+p)
 if str(c.type).startswith('PCIE_2_1'):
  for p in ['USERCLK','USERCLK2','PIPECLK']:add(c.ports[p].net,125.0,name+'.'+p)
 if str(c.type).startswith('MMCME2_ADV') and name=='MMCME2_ADV':add(c.ports['CLKIN1'].net,100.0,'PCIe MMCM input')
 if name=='v32.mmcm':add(c.ports['CLKIN1'].net,50.0,'MCPU MMCM input (raw 50 MHz)')
for n,f in [('history.tck_buf',50.0),('oob_probe.source_buf',100.0),('rx_probe.ref_buf',50.0)]:add(ctx.cells[n].ports['O'].net,f,n)
for n in ['from558_clk','clk125_clk']:
 if n in ctx.nets:add(ctx.nets[n],125.0,n)
add(ctx.cells['v32.clkbuf'].ports['O'].net,40.0,'MCPU sys_clk 40 MHz (v32 MMCM)')
with open('CLOCK-DOMAINS.json','w')as out:json.dump(clocks,out,indent=2)
print('C11 PCIe clocks',len(clocks))

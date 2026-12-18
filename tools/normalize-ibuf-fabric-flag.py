#!/usr/bin/env python3
"""Guarded legacy-FASM correction for the qualified Kintex-7 GTE2 clock profile.

An original implementation of the upstream behavior, without copying source:
a GTE2 source with both dedicated GT-reference and fabric clock consumers must
not emit its IN_USE feature. This tool only removes a proven erroneous flag;
it never adds settings or changes JSON, clocks, routes, or unrelated FASM.
"""
from pathlib import Path
import argparse
import hashlib
import json
import re

SUPPORTED_PARTS={'xc7k325tffg676-1','xc7k325tffg676-2'}
FABRIC_CLOCK_PORTS={'BUFG':{'I'},'BUFGCTRL':{'I0','I1'},'FDRE':{'C'},'FDSE':{'C'},'FDCE':{'C'},'FDPE':{'C'}}
GT_TYPES={'GTXE2_CHANNEL','GTXE2_COMMON'}

class GuardError(ValueError):pass

def require(condition,message):
    if not condition:raise GuardError(message)

def boolean(value):
    if value in ('TRUE','true'):return True
    if value in ('FALSE','false'):return False
    require(isinstance(value,str)and re.fullmatch('[01]+',value)is not None,'Unsupported Boolean parameter encoding')
    return bool(int(value,2))

def module(document):
    require(isinstance(document,dict)and isinstance(document.get('modules'),dict),'Malformed netlist document')
    candidates=[m for m in document['modules'].values()if isinstance(m.get('cells'),dict)and m['cells']and not boolean(m.get('attributes',{}).get('blackbox','0'))]
    require(len(candidates)==1,'Ambiguous/nonflattened active top module')
    m=candidates[0]
    require(isinstance(m.get('cells'),dict)and isinstance(m.get('ports',{}),dict),'Malformed module')
    return m

def consumers(m,bit,owner,owner_port):
    drivers=[];loads=[]
    for name,cell in m['cells'].items():
        require(isinstance(cell.get('connections'),dict),'Missing cell connections')
        for port,values in cell['connections'].items():
            if bit not in values:continue
            direction=cell.get('port_directions',{}).get(port)
            require(direction in ('input','output'),'Ambiguous port direction for clock net')
            require(values==[bit],'Clock source appears in an unsupported bus connection')
            if direction=='output':drivers.append((name,port))
            else:loads.append((name,cell,port))
    require(drivers==[(owner,owner_port)] or set(drivers)=={(owner,owner_port)} and len(drivers)==1,'Clock net has ambiguous/multiple drivers')
    require(not any(bit in p['bits']for p in m.get('ports',{}).values()),'Clock output directly exposed as a top-level port')
    return loads

def normalize(prepack,routed,text,tilegrid,part):
    """Pure function: return corrected FASM and a detailed plan; never mutate inputs."""
    require(part in SUPPORTED_PARTS,'Part outside the verified Kintex-7 FFG676 profile')
    pm,rm=module(prepack),module(routed)
    buffers=[(n,c)for n,c in pm['cells'].items()if c.get('type')=='IBUFDS_GTE2']
    require(bool(buffers),'No IBUFDS_GTE2 source found')
    lines=text.splitlines(keepends=True);remove=set();plans=[];sites_seen=set();source_bits=set()
    for name,cell in buffers:
        require(name in rm['cells']and rm['cells'][name].get('type')=='IBUFDS_GTE2','Routed source identity/type differs')
        params=cell.get('parameters',{})
        require(set(params)<= {'CLKCM_CFG','CLKRCV_TRST','CLKSWING_CFG'},'Unknown IBUFDS_GTE2 setting')
        require(boolean(params.get('CLKCM_CFG','TRUE'))and boolean(params.get('CLKRCV_TRST','TRUE')),'Unqualified GTE2 common-mode/reset setting')
        if 'CLKSWING_CFG'in params:require(int(params['CLKSWING_CFG'],2)==3,'Unqualified GTE2 swing setting')
        require(cell['connections'].get('CEB')==['0'],'Only a continuously enabled source is qualified')
        bel=rm['cells'][name].get('attributes',{}).get('NEXTPNR_BEL','')
        match=re.fullmatch(r'(IBUFDS_GTE2_X\d+Y\d+)/IBUFDS_GTE2',bel)
        require(match is not None,'Missing/ambiguous placed GTE2 BEL');site=match.group(1)
        require(site not in sites_seen,'Two GTE2 sources occupy the same site');sites_seen.add(site)
        matches=[(n,t)for n,t in tilegrid.items()if site in t.get('sites',{})]
        require(len(matches)==1,'Ambiguous GTE2 tile mapping');tile,entry=matches[0]
        require(entry.get('type')=='GTX_COMMON','Unsupported GTE2 tile family')
        siblings=[s for s,kind in entry['sites'].items()if kind=='IBUFDS_GTE2']
        require(len(siblings)==2 and all(re.fullmatch(r'IBUFDS_GTE2_X\d+Y\d+',s)for s in siblings),'Unsupported GTE2 site arrangement')
        siblings.sort(key=lambda s:int(s.rsplit('Y',1)[1]));relative=siblings.index(site)
        prefix=tile+'.IBUFDS_GTE2_Y'+str(relative)
        feature=prefix+'.IN_USE'
        for suffix in ['CLKCM_CFG','CLKRCV_TRST']:
            require(sum(l.strip()==prefix+'.'+suffix for l in lines)==1,'Legacy FASM lacks the qualified GTE2 setting '+suffix)
        flag_rows=[]
        for i,line in enumerate(lines):
            content=line.split('#',1)[0].strip()
            if not content:continue
            if content==feature:flag_rows.append(i)
            elif re.match(re.escape(feature)+r'(?:\s|=|\[|$)',content):
                raise GuardError('Unsupported IN_USE assignment syntax')
        require(len(flag_rows)<=1,'Duplicate IN_USE feature')
        dedicated=[];fabric=[]
        for output in ['O','ODIV2']:
            values=cell['connections'].get(output)
            if values is None:continue
            require(len(values)==1 and isinstance(values[0],int),'Malformed GTE2 clock output')
            bit=values[0];require(bit not in source_bits,'GTE2 clock outputs alias each other');source_bits.add(bit)
            require(cell.get('port_directions',{}).get(output)=='output','Wrong GTE2 clock output direction')
            for other,consumer,port in consumers(pm,bit,name,output):
                record={'cell':other,'type':consumer['type'],'port':port,'source_output':output}
                if consumer['type']in GT_TYPES and port in ('GTREFCLK0','GTREFCLK1'):
                    require(output=='O','Dedicated GT reference unexpectedly driven from ODIV2')
                    require(port=='GTREFCLK'+str(relative),'Logical reference selector does not match the placed buffer')
                    require(other in rm['cells']and rm['cells'][other]['type']==consumer['type'],'Routed GT consumer identity differs')
                    flag=rm['cells'][other].get('parameters',{}).get('_GTREFCLK'+str(relative)+'_USED','0')
                    require(boolean(flag),'Routed GT reference-use flag is missing')
                    dedicated.append(record)
                else:
                    require(port in FABRIC_CLOCK_PORTS.get(consumer['type'],set()),'Unknown/nonclock consumer outside the proven fabric profile: '+other+'.'+port)
                    require(other in rm['cells'],'Fabric clock consumer was removed/renamed after packing')
                    packed=rm['cells'][other]
                    expected_type='BUFGCTRL'if consumer['type']in ('BUFG','BUFGCTRL')else 'SLICE_FFX'
                    packed_port='I0'if consumer['type']=='BUFG'else ('CK'if consumer['type'].startswith('FD')else port)
                    require(packed.get('type')==expected_type,'Unexpected packed clock-consumer type')
                    actual_source=rm['cells'][name].get('connections',{}).get(output)
                    require(actual_source is not None and packed.get('connections',{}).get(packed_port)==actual_source,'Fabric clock source/consumer identity differs after packing')
                    record['packed_type']=expected_type;record['packed_port']=packed_port
                    fabric.append(record)
        require(bool(dedicated),'No proven dedicated GTX reference consumer; clear-only profile does not cover this source')
        if fabric and flag_rows:remove.add(flag_rows[0])
        if not fabric:require(bool(flag_rows),'GT-only source lacks required IN_USE; tool does not insert settings')
        plans.append({'source_cell':name,'placed_site':site,'tile':tile,'relative_site_index':relative,'feature':feature,'dedicated_gt_consumers':dedicated,'fabric_clock_consumers':fabric,'upstream_expected_in_use':not bool(fabric),'flag_was_present':bool(flag_rows),'removed':bool(fabric and flag_rows)})
    result=''.join(line for i,line in enumerate(lines)if i not in remove)
    old={l.strip()for l in lines if l.strip()and not l.lstrip().startswith('#')}
    new={l.strip()for l in result.splitlines()if l.strip()and not l.lstrip().startswith('#')}
    removed=[p['feature']for p in plans if p['removed']]
    require(old-new==set(removed)and not(new-old),'Unexpected unrelated FASM modification')
    return result,{'scope':'Guarded clear-only GTE2 correction; qualified Kintex-7 continuously enabled source with proven dedicated and fabric clock consumers. Not hardware acceptance.','part':part,'sources':plans,'features_removed':removed,'features_added':[],'all_other_lines_preserved':True,'upstream_behavior_reference':'openXC7/nextpnr f6504d2, IBUFDS GTE2 GT-reference/fabric-use condition; implementation here is original and no upstream source was copied.'}

def main():
    parser=argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--prepack',type=Path,required=True);parser.add_argument('--routed',type=Path,required=True)
    parser.add_argument('--legacy-fasm',type=Path,required=True);parser.add_argument('--output',type=Path,required=True)
    parser.add_argument('--report',type=Path,required=True);parser.add_argument('--part',required=True)
    parser.add_argument('--db-root',type=Path,required=True,help='prjxray-db/kintex7')
    args=parser.parse_args();grid=args.db_root/'xc7k325t/tilegrid.json'
    inputs=[args.prepack,args.routed,args.legacy_fasm,grid]
    require(args.output.resolve()not in {p.resolve()for p in inputs},'Refusing to overwrite input evidence')
    require(args.report.resolve()not in {p.resolve()for p in inputs+[args.output]},'Report path conflicts with input/output evidence')
    text,report=normalize(json.loads(args.prepack.read_text()),json.loads(args.routed.read_text()),args.legacy_fasm.read_text(),json.loads(grid.read_text()),args.part)
    report['input_sha256']={str(p):hashlib.sha256(p.read_bytes()).hexdigest()for p in inputs}
    report['output_sha256']=hashlib.sha256(text.encode()).hexdigest()
    args.output.write_text(text);args.report.write_text(json.dumps(report,indent=2)+'\n')
    print(json.dumps({'features_removed':report['features_removed'],'output':str(args.output),'report':str(args.report)},indent=2))
if __name__=='__main__':main()

"""Generate one combinational process per target to avoid grouped ready/valid delta cycles.
Local emitter adaptation, not a dependency source edit. Synthesized function is unchanged.
"""
def install():
 from litex.gen.fhdl import verilog as v
 def emit(f, ns, comb_cycle_policy="warn"):
  if not f.comb:return "\n"
  v._handle_comb_cycles(f, ns, comb_cycle_policy)
  out=[]
  for targets, statements in v._group_by_targets(f.comb):
   if v._use_wire(statements):
    out.append("assign "+v._generate_node(ns,v.AssignType.BLOCKING,0,statements[0]))
   else:
    for target in sorted(targets,key=lambda x:ns.get_name(x)):
     out.append("always_comb begin\n    "+ns.get_name(target)+" = "+v._generate_expression(ns,target.reset)[0]+";\n"+v._generate_node(ns,v.AssignType.BLOCKING,1,statements,target)+"end\n")
  return "".join(out)+"\n"
 v._generate_combinatorial_logic=emit

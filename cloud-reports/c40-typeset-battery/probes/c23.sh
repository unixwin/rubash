# Assign inside the loop body with an untyped control variable
typeset -u name
for src in ash bEeCh; do name=$src; echo "$name"; done

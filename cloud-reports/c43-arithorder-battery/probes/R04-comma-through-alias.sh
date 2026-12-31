x=2 y=0 step='y+=x, ++x' route=step
v=$(( route, route, x+y ))
printf 'v=%s x=%s y=%s route=%s step=%s\n' "${v}" "${x}" "${y}" "${route}" "${step}"

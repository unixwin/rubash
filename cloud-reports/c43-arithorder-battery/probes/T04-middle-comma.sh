x=2 y=5
v=$(( --x ? y+=x, x+=y, y++ : ++x ))
printf 'v=%s x=%s y=%s\n' "${v}" "${x}" "${y}"

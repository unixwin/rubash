a=(A 'b c' a)
printf '%s\n' "${v:-L"${a[@]/%a/}"R}" "${a[@]/a/$((${u:-2} + 1))}" > >(cat)

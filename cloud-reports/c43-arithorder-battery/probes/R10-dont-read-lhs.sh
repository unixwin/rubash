x=2 thunk='x+=7' outer=thunk
v=$(( outer=x++, outer+x ))
printf 'v=%s x=%s thunk=%s outer=%s\n' "${v}" "${x}" "${thunk}" "${outer}"

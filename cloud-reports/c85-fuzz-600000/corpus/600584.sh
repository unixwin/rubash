x=ax
i=0
until (( i >= 3 )); do
  (( ++i ))
  if (( i == 2 )); then continue; fi
  outer() {
    local x=$1
    inner() {
      local -i n=$#
      v=$(
        (( n+=1 ))
        printf '%s\n' "68:$x:$i:$j"
        (exit 4)
      )
      echo "sub:$?:$v"
      return 3
    }
    inner a "$x" || echo "caught:$?"
    echo "fn:$?:$x"
  }
  outer ab "$x"
  :
done
exit "$?"

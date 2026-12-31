x=ab
i=0
until (( i >= 3 )); do
  (( ++i ))
  echo "iter:$?:$i"
  outer() {
    local x=$1
    inner() {
      local x=$1
      trap 'echo "DEBUG:$?:$x"' DEBUG
      (( n+=1 ))
      printf '%s\n' "18:$x:$1:$#"
      (exit 2)
      trap - DEBUG
      return 0
    }
    inner a "$x" || echo "caught:$?"
    echo "fn:$?:$x"
  }
  outer ab "$x"
  if (( i > 1 )); then continue; fi
done

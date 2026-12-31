x=a
i=0
until (( i >= 2 )); do
  (( ++i ))
  :
  outer() {
    local x=$1
    inner() {
      local v=$x
      v=$(
        ! false && {
          (( n+=1 ))
          printf '%s ' "95:$x:$1:$#"
          (exit 7)
        } || echo "fallback:$?"
      )
      echo "sub:$?:$v"
      return 0
    }
    inner "$@"
    echo "fn:$?:$x"
  }
  outer "$x" b
  if (( i == 2 )); then continue; fi
done

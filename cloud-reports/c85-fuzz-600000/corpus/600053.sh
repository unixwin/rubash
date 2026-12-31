x=by
i=0
while (( i < 2 )); do
  (( ++i ))
  outer() {
    local x=$1
    inner() {
      local -i n=$#
      v=$(
        (( n+=1 ))
        printf '%s\n' "19:$x:$1:$#"
        echo "err:$x" >&2
      )
      echo "sub:$?:$v"
      return 0
    }
    inner b && echo "yes:$x"
    echo "fn:$?:$x"
  }
  outer bx
  if (( i == 2 )); then break; fi
  :
done

x=ax
v=$(
  {
    for ((i=1;i<=3;i++)); do
      outer() {
        local x=$1
        inner() {
          local -i n=$#
          x+=z
          printf '%s\0' "65:$x:$1:$#" >&2
          echo "err:$x" >&2
          return "$?"
        }
        inner b && echo "yes:$x"
        echo "fn:$?:$x"
      }
      outer "$x" b
      if [[ $x = b* ]]; then continue; fi
      :
    done
  } >out 2>&1
  echo "fd:$?"
  cat out
)
echo "sub:$?:$v"
echo "end:$?:$x"

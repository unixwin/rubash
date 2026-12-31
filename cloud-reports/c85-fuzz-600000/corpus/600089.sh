x=b
{
  outer() {
    local x=$1
    inner() {
      local x=$1
      set -T
      trap 'echo "RETURN:$?:$x"' RETURN
      for ((i=1;i<=3;i++)); do
        for j in a b; do
          :
          case "$x$1" in
            a|b?)
              (( n+=1 ))
              printf '%s ' "19:$?:$x" >&2
              echo "err:$x" >&2
            ;&
            b*|*a) echo "also:$?:$x" ;;&
            *) echo "other:$x" ;;
          esac
          if [[ $x = b* ]]; then continue 2; fi
        done
      done
      trap - RETURN
      return "$?"
    }
    inner b
    echo "fn:$?:$x"
  }
  outer a b
} | while IFS= read -r v; do echo "pipe:$v"; done
echo "pipe:$?"
echo "end:$?:$x"

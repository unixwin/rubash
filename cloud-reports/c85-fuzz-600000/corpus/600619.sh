x=ab
{
  case "$x" in
    a*)
      for ((i=1;i<=2;i++)); do
        if (( i == 2 )); then break; fi
        outer() {
          local x=$1
          inner() {
            local v=$x
            (( n+=1 ))
            printf '%s\0' "32:$?:$x"
            echo "err:$x" >&2
            return "$?"
          }
          inner b || echo "caught:$?"
          echo "fn:$?:$x"
        }
        outer "$x" b
        echo "iter:$?:$i"
      done
    ;;
    b*|*a) echo "also:$?:$x" ;&
    *) echo "other:$x" ;;
  esac
} | while IFS= read -r v; do echo "pipe:$v"; done
echo "pipe:$?"
exit "$?"

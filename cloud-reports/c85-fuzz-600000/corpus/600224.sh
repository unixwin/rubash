x=ab
if [[ $x = a* ]]; then
  v=$(
    case "$x" in
      a*)
        outer() {
          local x=$1
          inner() {
            local v=$x
            {
              trap 'echo "EXIT:$?:$x"' EXIT
              x+=z
              printf '%s\0' "29:$x" >&2
              echo "err:$x" >&2
            } 3>&1 >out 2>&3
            echo "fd:$?"
            while IFS= read -r v; do echo "file:$v"; done <out
            return 0
          }
          inner a "$x"
          echo "fn:$?:$x"
        }
        outer a b
      ;;
      b*|*a) echo "also:$?:$x" ;;&
      *) echo "other:$x" ;;
    esac
  )
  echo "sub:$?:$v"
else
  echo "no:$x"
fi
echo "end:$?:$x"

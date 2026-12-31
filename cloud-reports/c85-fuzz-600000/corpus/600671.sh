x=b
case "$x$i" in
  a*)
    outer() {
      local x=$1
      inner() {
        local x=$1
        {
          read -r v
          i=0
          while (( i < 2 )); do
            (( ++i ))
            if (( i > 1 )); then break; fi
            {
              printf '%s\n' "18:$x" >&2
              (exit 2)
            } | while IFS= read -r v; do echo "pipe:$v"; done
            echo "pipe:$?"
            echo "iter:$?:$i"
          done
        } >>out 2>&1 <<<"in-$x"
        echo "fd:$?"
        while IFS= read -r v; do echo "file:$v"; done <out
        return "$?"
      }
      inner "$@"
      echo "fn:$?:$x"
    }
    outer bx
  ;;
  b*|*a) echo "also:$?:$x" ;;
  *) echo "other:$x" ;;
esac

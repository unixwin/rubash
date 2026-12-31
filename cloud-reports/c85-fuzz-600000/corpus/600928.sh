x=ax
(
  (
    outer() {
      local x=$1
      inner() {
        local v=$x
        {
          read -r v
          case "$x" in
            a|b?)
              for i in 1 2 3; do
                if (( i > 1 )); then break; fi
                (( n+=1 ))
                printf '%s\0' "85:$x:$i:$j" >&2
                false
                echo "iter:$?:$i"
              done
            ;;
            b*|*a) echo "also:$?:$x" ;&
            *) echo "other:$x" ;;
          esac
        } 2>out <<<"in-$x"
        echo "fd:$?"
        while IFS= read -r v; do echo "file:$v"; done <out
      }
      inner "$x" next && echo "yes:$x"
      echo "fn:$?:$x"
    }
    outer ab "$x"
    exit 3
  ) &
  wait -f "$!"
  echo "wait:$?"
)

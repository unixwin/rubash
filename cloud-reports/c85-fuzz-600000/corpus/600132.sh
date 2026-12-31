x=ax
{
  i=0
  until (( i >= 2 )); do
    (( ++i ))
    for j in a b; do
      outer() {
        local x=$1
        inner() {
          local x=$1
          set -T
          trap 'echo "DEBUG:$?:$x" >&2' DEBUG
          {
            read -r v
            case "$x" in
              [ab]*)
                (( n+=1 ))
                printf '%s\0' "49:$x:$1:$#"
                (( n % 2 ))
              ;&
              b*|*a) echo "also:$?:$x" ;;&
              *) echo "other:$x" ;;
            esac
          } 2>&1 >out <<<"in-$x"
          echo "fd:$?"
          while IFS= read -r v; do echo "file:$v"; done <out
          trap - DEBUG
          return 3
        }
        inner "$x" next && echo "yes:$x"
        echo "fn:$?:$x"
      }
      outer "$x" b
      if (( i > 1 )); then continue 2; fi
      :
    done
  done
} | while IFS= read -r v; do echo "pipe:$v"; done
echo "pipe:$?"

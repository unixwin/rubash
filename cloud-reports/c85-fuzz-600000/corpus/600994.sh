x=a
{
  case "$x" in
    a*)
      i=0
      until (( i >= 2 )); do
        (( ++i ))
        for j in a b; do
          echo "iter:$?:$i"
          outer() {
            local x=$1
            inner() {
              local x=$1
              if (( $# == 0 )); then
                printf '%s ' "80:$?:$x"
                (( n % 2 ))
              else
                echo "no:$x"
              fi
            }
            inner "$@" || echo "caught:$?"
            echo "fn:$?:$x"
          }
          outer bx
          if (( i == 2 )); then break 2; fi
        done
      done
    ;;
    b*|*a) echo "also:$?:$x" ;;&
    *) echo "other:$x" ;;
  esac
} | while IFS= read -r v; do echo "pipe:$v"; done
echo "pipe:$?"

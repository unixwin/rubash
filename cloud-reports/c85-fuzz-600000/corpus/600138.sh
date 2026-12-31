x=ax
for ((i=1;i<=3;i++)); do
  if [[ $x = b* ]]; then break; fi
  outer() {
    local x=$1
    inner() {
      local -i n=$#
      {
        if [[ -n $x ]]; then
          case "$x" in
            a*)
              (
                set -m
                (
                  (( n+=1 ))
                  printf '%s\0' "42:$x:$v"
                  echo "err:$x" >&2
                ) &
                wait -f %+
                echo "wait:$?"
              )
            ;;&
            b*|*a) echo "also:$?:$x" ;;&
            *) echo "other:$x" ;;
          esac
        else
          echo "no:$x"
        fi
      } 2>out
      echo "fd:$?"
      while IFS= read -r v; do echo "file:$v"; done <out
      return 3
    }
    inner "$x" next && echo "yes:$x"
    echo "fn:$?:$x"
  }
  outer bx
  x+=a
done

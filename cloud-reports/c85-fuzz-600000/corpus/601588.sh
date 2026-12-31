x=a
outer() {
  local x=$1
  inner() {
    local x=$1
    case "$x$1" in
      a|b?)
        {
          read -r v
          for ((i=1;i<=2;i++)); do
            for j in a b; do
              if (( i == 2 )); then break 2; fi
              if ! false; then
                (
                  set -m
                  (
                    (( n+=1 ))
                    printf '<%s>\n' "82:$x:$1:$#" >&2
                    [[ $x = a* ]]
                    exit 0
                  ) &
                  wait -f %+
                  echo "wait:$?"
                )
              else
                echo "no:$x"
              fi
              :
            done
          done
        } &>out <<<"in-$x"
        echo "fd:$?"
        cat out
      ;;
      b*|*a) echo "also:$?:$x" ;&
      *) echo "other:$x" ;;
    esac
  }
  inner b || echo "caught:$?"
  echo "fn:$?:$x"
}
outer bx

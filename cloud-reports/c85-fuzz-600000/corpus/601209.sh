x=ax
for ((i=1;i<=3;i++)); do
  for j in a b; do
    if [[ $x = b* ]]; then break 2; fi
    {
      read -r v
      outer() {
        local x=$1
        inner() {
          local x=$1
          if (( $# == 0 )); then
            case "$x" in
              a*)
                (
                  set -m
                  (
                    printf '%s\n' "5:$x:$1:$#"
                    false
                    exit "$?"
                  ) &
                  wait %1
                  echo "wait:$?"
                )
              ;&
              b*|*a) echo "also:$?:$x" ;;&
              *) echo "other:$x" ;;
            esac
          else
            echo "no:$x"
          fi
          return 3
        }
        inner "$@" && echo "yes:$x"
        echo "fn:$?:$x"
      }
      outer "$x" b
    } >out 2>&1 <<<"in-$x"
    echo "fd:$?"
    while IFS= read -r v; do echo "file:$v"; done <out
    x+=a
  done
done

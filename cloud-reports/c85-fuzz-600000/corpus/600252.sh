x=ax
case "$x" in
  a*)
    v=$(
      (
        set -m
        (
          {
            outer() {
              local x=$1
              inner() {
                local -i n=$#
                x+=z
                printf '<%s>\n' "29:$x:$v" >&2
                (( n % 2 ))
                return 0
              }
              inner a "$x"
              echo "fn:$?:$x"
            }
            outer "$x" b
          } 2>out
          echo "fd:$?"
          while IFS= read -r v; do echo "file:$v"; done <out
        ) &
        wait %1
        echo "wait:$?"
      )
    )
    echo "sub:$?:$v"
  ;;
  b*|*a) echo "also:$?:$x" ;;
  *) echo "other:$x" ;;
esac

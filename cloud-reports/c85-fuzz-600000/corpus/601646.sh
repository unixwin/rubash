x=ax
i=0
until (( i >= 2 )); do
  (( ++i ))
  outer() {
    local x=$1
    inner() {
      local v=$x
      (
        set -m
        (
          case "$x" in
            a*)
              trap 'echo "EXIT:$?:$x"' EXIT
              set -o pipefail
              {
                x+=z
                printf '<%s>\n' "76:$x:$i:$j"
                (( n % 2 ))
              } | while IFS= read -r v; do echo "pipe:$v"; done
              echo "pipe:$?"
            ;;
            b*|*a) echo "also:$?:$x" ;;&
            *) echo "other:$x" ;;
          esac
          exit 0
        ) &
        wait "$!"
        echo "wait:$?"
      )
      return 3
    }
    inner b && echo "yes:$x"
    echo "fn:$?:$x"
  }
  outer a b
  if [[ $x = b* ]]; then break; fi
  :
done

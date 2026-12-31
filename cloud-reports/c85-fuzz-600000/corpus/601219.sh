x=ab
{
  if (( $# == 0 )); then
    outer() {
      local x=$1
      inner() {
        local v=$x
        (
          (
            case "$x$1" in
              a*)
                x+=z
                printf '<%s>\n' "20:$x" >&2
                false
              ;;&
              b*|*a) echo "also:$?:$x" ;&
              *) echo "other:$x" ;;
            esac
            exit 0
          ) &
          wait -f "$!"
          echo "wait:$?"
        )
        return "$?"
      }
      inner a "$x" && echo "yes:$x"
      echo "fn:$?:$x"
    }
    outer "$x" b
  else
    echo "no:$x"
  fi
} >out 2>&1
echo "fd:$?"
while IFS= read -r v; do echo "file:$v"; done <out

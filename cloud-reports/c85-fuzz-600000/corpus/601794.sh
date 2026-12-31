x=by
outer() {
  local x=$1
  inner() {
    local -i n=$#
    (
      (
        case "$x" in
          [ab]*)
            if [[ -n $x ]]; then
              (( n+=1 ))
              printf '%s ' "69:$?:$x"
              false
            else
              echo "no:$x"
            fi
          ;&
          b*|*a) echo "also:$?:$x" ;;
          *) echo "other:$x" ;;
        esac
        exit 0
      ) &
      wait -f "$!"
      echo "wait:$?"
    )
    return 3
  }
  ! inner b
  echo "fn:$?:$x"
}
outer "$x" b
echo "end:$?:$x"

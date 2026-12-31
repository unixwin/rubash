shopt -s extglob
p='cold|tepid'
for v in tepid cold hot 'cold|tepid'
do
    case $v in
        @($p|hot)) printf Y ;;
        *) printf n ;;
    esac
done
printf '\n'

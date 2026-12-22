import type { Me, Permission, PermissionDef } from "../types";

/** Whether `me` may give this permission to a role, a position or a person.
 *  Only their role's count: a seat's powers can be used, not passed on. The
 *  server refuses the rest (`CurrentUser::can_pass_on`). */
export const canPassOn = (me: Me, p: Permission) => me.role_permissions.includes(p);

/** Why `me` can't give a permission, or undefined when they can. */
export function whyNot(me: Me, p: Permission) {
  if (canPassOn(me, p)) return undefined;
  return me.permissions.includes(p)
    ? "You have this through a position, not your role, so you can't give it to others."
    : "You don't have this permission, so you can't give it.";
}

/** The permissions a role or position gives, one tick box each. */
export function PermissionPicker({
  me,
  legend,
  perms,
  chosen,
  onChange,
}: {
  me: Me;
  legend: string;
  perms: PermissionDef[];
  chosen: Permission[];
  onChange: (next: Permission[]) => void;
}) {
  const bySeat = perms.some((p) => me.permissions.includes(p.key) && !canPassOn(me, p.key));
  return (
    <>
      <fieldset className="perm-grid">
        <legend>{legend}</legend>
        {perms.map((p) => {
          const no = whyNot(me, p.key);
          return (
            <label key={p.key} className={`perm ${no ? "is-locked" : ""}`} title={no}>
              <input
                type="checkbox"
                checked={chosen.includes(p.key)}
                disabled={!!no}
                onChange={(e) => onChange(e.target.checked ? [...chosen, p.key] : chosen.filter((x) => x !== p.key))}
              />
              <span>
                <span className="perm-label">{p.label}</span>
                <span className="perm-desc">{p.description}</span>
              </span>
            </label>
          );
        })}
      </fieldset>
      {bySeat && <p className="hint">You can only give what your role allows. What you can do through a position ends with your term, so you can't pass it on.</p>}
    </>
  );
}

(function () {
  const ACTIVE = "portfolio-menu__item--active";

  const menu = document.querySelector(".portfolio-menu");
  if (!menu) return;

  initMenu();

  function initMenu() {
    const elements = menu.querySelectorAll("li");

    elements.forEach((e) => {
      e.addEventListener("click", onClick);
    });
  }

  /**
   *
   * @param {MouseEvent} event
   */
  function onClick(event) {
    const active = document.querySelector(`.${ACTIVE}`);

    if (active) {
      active.classList.remove(ACTIVE);
    }

    event.target.classList.add(ACTIVE);
  }
})();

package shop;

public class OrderController {
    private final OrderService service;

    public OrderController(OrderService service) {
        this.service = service;
    }

    public int checkout(int total) {
        int pay = service.discountedTotal(total);
        int points = service.loyaltyPoints(pay);
        return pay - points;
    }

    public void cancelOrder(String id) {
        service.cancel(id);
    }
}
